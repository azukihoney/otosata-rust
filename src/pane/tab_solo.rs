//! タブ単位の例外(段階2e)。Python 版 `pane.py` の `_unmute_quiet_browser_for_tab`・`start_tab_solo`・`stop_tab_solo`・
//! `_restore_tab_mutes`・`on_tab_solo_invalidated` にあたる。
//!
//! ソロで黙らせたブラウザの中の、1つのタブだけを聞きたい(11/19 ユーザー報告: ソロ中にタブの行で M を押しても
//! 鳴らなかった)。ブラウザのミュートを外すと全部のタブが鳴るので、順番が決まっている:
//!
//! 1. 拡張に、ほかのタブを黙らせてもらう(`soloTabStart`)。
//! 2. 返事が来てから、ワーカーにブラウザのミュートを外してもらう(`TabMute { muted: false }`)。→ 聞いている(Active)
//! 3. 止めるときは逆順: ブラウザを黙らせ直す(`TabMute { muted: true }`)→ 拡張にタブのミュートを戻してもらう
//!    (`soloTabRestore`)→ ワーカーに「戻し終えた」を伝える(`TabReady`)。
//!
//! 段階(`TabSoloPhase`)と、止めたあとに続けること(`Next`: ソロ・解除・出力先の切り替え・別のタブ)を持つ。
//! 拡張の返事・ワーカーの結果が届いたら、この段階で次を決める。拡張とつながり直した直後(hello の前)は
//! 戻しを送らない(断られるので。11/20 PC-A の C1)。
//!
//! ワーカーへの頼みは、拡張への命令と同じく、ペインが積んで窓の側が送る(`flush_tab_solo_audio`)。

use std::collections::HashMap;
use std::time::Instant;

use super::tabs::{TabCommand, TabOp, tab_key};
use super::{AudioPort, Effect, Pane};
use crate::audio_worker::{CommandStatus, Op};
use crate::bridge::TabInfo;

/// タブの例外の段階。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabSoloPhase {
    #[default]
    Idle,
    /// 拡張がほかのタブを黙らせるのを待っている(ブラウザはまだ黙ったまま)。
    Preparing,
    /// ブラウザのミュートを外して、そのタブだけを聞いている。
    Active,
    /// ブラウザの黙らせ直し、またはタブのミュートの戻しの返事を待っている。
    Restoring,
    /// タブのミュートを戻す必要がある(拡張がつながったら・頼まれたら送る)。
    RestorePending,
}

impl TabSoloPhase {
    fn name(self) -> &'static str {
        match self {
            TabSoloPhase::Idle => "-",
            TabSoloPhase::Preparing => "preparing",
            TabSoloPhase::Active => "active",
            TabSoloPhase::Restoring => "restoring",
            TabSoloPhase::RestorePending => "restore_pending",
        }
    }
}

/// 例外を止めたあとに続けること(Python 版の `_tab_solo_next` の関数の代わり)。
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// その行でソロ(付け替え・解除)。
    Solo(String),
    /// ソロを解く。
    Unsolo,
    /// その出力先の行へ切り替える。
    Device(String),
    /// 別のタブの行で、もう一度タブの例外を始める(ソロ中なら)。
    UnmuteForTab(String),
    /// 常駐を終える(段階2f で使う)。
    Quit,
}

/// ワーカーへの頼みの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Unmute,
    Remute,
    /// 「戻し終えた」(結果は見ない)。
    Ready,
}

#[derive(Debug, Default)]
pub(super) struct TabSolo {
    pub(super) phase: TabSoloPhase,
    tab: Option<TabInfo>,
    browser: Option<String>,
    generation: u64,
    stop_requested: bool,
    next: Option<Next>,
    /// 上の段に出す失敗(戻せたら消す)。
    pub(super) error: String,
    /// hello の前に届いた「タブの状態が変わった」(hello の後で扱う)。
    invalidated_before_ready: Option<String>,
    /// 返事を待っている拡張の命令。
    start_id: Option<u64>,
    restore_id: Option<u64>,
    /// 結果を待っているワーカーへの頼み。
    audio: HashMap<u64, Purpose>,
    /// 送る前のワーカーへの頼み((命令, ブラウザの key, 種類))。
    audio_out: Vec<(Op, String, Purpose)>,
    /// 常駐のログに書く行。
    log: Vec<String>,
    /// タブの戻しに失敗した(常駐の終了を止める知らせ。段階2f)。
    failed: Option<String>,
}

const NOTE_OFFLINE: &str = "拡張が未接続のため、タブだけを聞く操作を開始できません";

impl Pane {
    pub fn tab_solo_phase(&self) -> TabSoloPhase {
        self.tab_solo.phase
    }

    /// 上の段に出すタブの例外の失敗(無ければ空)。
    pub fn tab_solo_error(&self) -> &str {
        &self.tab_solo.error
    }

    /// 終了の前のタブの戻しが済んだ(`Next::Quit` が実行された)。取り出したら消える(段階2f)。
    pub fn take_quit_ready(&mut self) -> bool {
        std::mem::take(&mut self.quit_ready)
    }

    /// 常駐のログに書く行を取り出す。
    pub fn take_tab_solo_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.tab_solo.log)
    }

    /// タブの戻しの失敗を取り出す(段階2f: 終了を止めて知らせる)。
    pub fn take_tab_solo_failure(&mut self) -> Option<String> {
        self.tab_solo.failed.take()
    }

    /// 拡張とつながり、hello で版が一致した。つながった直後(hello の前)の命令は断られる。
    pub(super) fn ext_ready(&self) -> bool {
        self.tabs.connected && self.tabs.protocol_ok == Some(true)
    }

    /// 仮の親が本物のブラウザの行に替わった。例外が指すブラウザも付け替える(段階2f)。
    pub(super) fn tab_solo_browser_renamed(&mut self, old: &str, new: &str) {
        if self.tab_solo.browser.as_deref() == Some(old) {
            self.tab_solo.browser = Some(new.to_owned());
        }
    }

    /// 例外が指しているブラウザ・タブ・世代(テスト用)。
    #[cfg(test)]
    pub(super) fn tab_solo_target(&self) -> (Option<&str>, Option<i64>, u64) {
        (
            self.tab_solo.browser.as_deref(),
            self.tab_solo.tab.as_ref().map(|t| t.id),
            self.tab_solo.generation,
        )
    }

    /// 例外の途中の形を作る(テスト用)。
    #[cfg(test)]
    pub(super) fn set_tab_solo_for_test(
        &mut self,
        phase: TabSoloPhase,
        tab: TabInfo,
        browser: &str,
        generation: u64,
    ) {
        self.tab_solo.phase = phase;
        self.tab_solo.tab = Some(tab);
        self.tab_solo.browser = Some(browser.to_owned());
        self.tab_solo.generation = generation;
    }

    /// 拡張と版までそろっているか(常駐の終了の判断に使う。段階2f)。
    pub fn is_ext_ready(&self) -> bool {
        self.ext_ready()
    }

    fn set_tab_solo_phase(&mut self, phase: TabSoloPhase) {
        let old = self.tab_solo.phase;
        self.tab_solo.phase = phase;
        if old != phase {
            let line = format!(
                "tab solo phase: {} -> {} connected={} proto_ok={:?}",
                old.name(),
                phase.name(),
                self.tabs.connected,
                self.tabs.protocol_ok
            );
            self.tab_solo.log.push(line);
        }
    }

    /// タブの行があるブラウザの行の key(仮の親は除く)。
    fn browser_key(&self) -> Option<String> {
        self.rows
            .iter()
            .find(|r| {
                !r.is_tab()
                    && r.key != super::tabs::BROWSER_SYNTHETIC_KEY
                    && super::tabs::is_browser(&r.name, &r.exe)
            })
            .map(|r| r.key.clone())
    }

    fn tab_solo_note(&mut self, text: &str) {
        if let Some(id) = self.tab_solo.tab.as_ref().map(|t| t.id) {
            let now = self.clock;
            self.set_note(&tab_key(id), text, (super::OpKind::Tab, 0), now);
            self.clamp_scroll();
        }
    }

    /// ソロ中で、ソロを始めた出力先から別の出力機器へ替わっている(機器が無い間は替わったとみなさない)。
    pub(super) fn solo_endpoint_moved(&self) -> bool {
        self.solo_key.is_some()
            && !self.solo_ep.is_empty()
            && !self.cur_ep.is_empty()
            && self.solo_ep != self.cur_ep
    }

    /// ソロ中のタブの M: 拡張がほかのタブを黙らせてから、ブラウザのミュートを外す。扱ったら true
    /// (false ならふつうのタブのミュート)。ブラウザ自身がソロ・ソロではない・ブラウザが鳴っている、なら扱わない。
    pub(super) fn unmute_quiet_browser_for_tab(&mut self, key: &str) -> bool {
        let Some(browser) = self.browser_key() else {
            return false;
        };
        if self.solo_key.is_none() || self.solo_key.as_deref() == Some(browser.as_str()) {
            return false;
        }
        if self.tab_solo.phase != TabSoloPhase::Idle {
            // 例外の途中: 同じタブなら止める。別のタブなら、止めてからそのタブで始め直す。
            if self.tab_solo.tab.as_ref().map(|t| tab_key(t.id)).as_deref() == Some(key) {
                self.stop_tab_solo(None);
            } else {
                self.stop_tab_solo(Some(Next::UnmuteForTab(key.to_owned())));
            }
            return true;
        }
        if !self.rows.iter().any(|r| r.key == browser && r.muted) {
            return false;
        }
        if let Some(tab) = self.tab_by_key(key).cloned() {
            self.start_tab_solo(tab, browser);
        }
        true
    }

    fn start_tab_solo(&mut self, tab: TabInfo, browser: String) {
        if !self.tabs.connected {
            let now = self.clock;
            self.set_note(&tab_key(tab.id), NOTE_OFFLINE, (super::OpKind::Tab, 0), now);
            return;
        }
        self.tab_solo.generation = self.solo_generation;
        self.tab_solo.stop_requested = false;
        self.tab_solo.error.clear();
        self.tabs.out.push(TabCommand {
            key: tab_key(tab.id),
            tab: tab.clone(),
            op: TabOp::SoloStart,
        });
        self.tab_solo.tab = Some(tab);
        self.tab_solo.browser = Some(browser);
        self.set_tab_solo_phase(TabSoloPhase::Preparing);
        self.tab_solo_note("タブだけを聞く準備中です");
    }

    /// 例外を止める(`after` は止めたあとに続けること)。止めている途中なら、続きだけ覚える。
    pub fn stop_tab_solo(&mut self, after: Option<Next>) {
        if self.tab_solo.phase == TabSoloPhase::Idle {
            if let Some(next) = after {
                self.tab_solo.next = Some(next); // 窓の側で port を持って実行する(すぐ)
                self.tab_solo.log.push("tab solo: run next now".to_owned());
                self.run_next_later = true;
            }
            return;
        }
        if after.is_some() {
            self.tab_solo.next = after;
        }
        match self.tab_solo.phase {
            TabSoloPhase::Preparing => {
                self.tab_solo.stop_requested = true;
                return;
            }
            TabSoloPhase::Restoring | TabSoloPhase::Idle => return,
            TabSoloPhase::RestorePending => {
                if self.ext_ready() {
                    self.restore_tab_mutes();
                }
                return;
            }
            TabSoloPhase::Active => {}
        }
        if self.solo_endpoint_moved() {
            // 新しい出力先のブラウザはソロで黙らせておらず、所有の記録も無いので、黙らせ直しは断られて例外が
            // 止まらない(11/21 査読 R1)。ソロはこのあと解くので、黙らせ直さずにタブの戻しへ進む。
            // 元の出力先のブラウザは、続く解除が元の値へ戻す(所有の照合は緩めない)。
            self.tab_solo
                .log
                .push("tab solo stop: endpoint moved, skip browser re-mute".to_owned());
            self.set_tab_solo_phase(TabSoloPhase::RestorePending);
            self.restore_tab_mutes();
            return;
        }
        self.set_tab_solo_phase(TabSoloPhase::Restoring);
        self.tab_solo_note("ブラウザとタブのミュートを復元中です");
        self.queue_tab_mute(true, Purpose::Remute);
    }

    fn queue_tab_mute(&mut self, muted: bool, purpose: Purpose) {
        let Some(browser) = self.tab_solo.browser.clone() else {
            return;
        };
        let generation = self.tab_solo.generation;
        self.tab_solo
            .audio_out
            .push((Op::TabMute { generation, muted }, browser, purpose));
    }

    fn restore_tab_mutes(&mut self) {
        if !self.ext_ready() {
            self.tab_solo_note("拡張の再接続後にタブのミュート復元を再確認します");
            return;
        }
        self.set_tab_solo_phase(TabSoloPhase::Restoring);
        // 起動直後に拡張の戻しの記録だけが残っている場合は、選んだタブもブラウザの所有も持たない(0 で頼む)。
        let id = self.tab_solo.tab.as_ref().map_or(0, |t| t.id);
        let tab = self
            .tab_solo
            .tab
            .clone()
            .unwrap_or_else(|| placeholder_tab(id));
        self.tabs.out.push(TabCommand {
            key: tab_key(id),
            tab,
            op: TabOp::SoloRestore(id),
        });
    }

    /// 拡張が「タブの状態が変わった」と知らせてきた(閉じた・再読み込み・前回の戻しの記録だけが残っている)。
    pub fn on_tab_solo_invalidated(&mut self, reason: &str) -> Vec<Effect> {
        let line = format!(
            "tab solo invalidated: reason={reason} phase={} ready={}",
            self.tab_solo.phase.name(),
            self.ext_ready()
        );
        self.tab_solo.log.push(line);
        match self.tab_solo.phase {
            TabSoloPhase::Preparing => {
                self.tab_solo.stop_requested = true;
                self.tab_solo_note(&format!("タブの状態が変わりました: {reason}"));
            }
            TabSoloPhase::Active => {
                self.tab_solo_note(&format!("タブの状態が変わりました: {reason}"));
                self.stop_tab_solo(None);
            }
            TabSoloPhase::RestorePending if self.ext_ready() => self.restore_tab_mutes(),
            TabSoloPhase::Idle if self.tabs.connected && !self.ext_ready() => {
                // 送っても断られる。hello の後で頼む
                self.tab_solo.invalidated_before_ready = Some(reason.to_owned());
            }
            TabSoloPhase::Idle if self.ext_ready() => {
                // 常駐を新しく起動した場合、拡張に前回の戻しの記録だけが残ることがある。ふつうの戻しと同じ段階で
                // 持ち、失敗のあとの S・終了・つなぎ直しでも頼み直せるようにする。
                self.set_tab_solo_phase(TabSoloPhase::RestorePending);
                self.restore_tab_mutes();
            }
            _ => {}
        }
        vec![Effect::Redraw]
    }

    /// 拡張とつながった/切れた・版が分かったときに呼ぶ(`tabs.rs` の set_connected・set_protocol_ok から)。
    pub(super) fn tab_solo_connection_changed(&mut self) {
        if !self.tabs.connected && self.tab_solo.phase == TabSoloPhase::Active {
            self.stop_tab_solo(None);
        }
        if !self.ext_ready() {
            return;
        }
        if self.tab_solo.phase == TabSoloPhase::RestorePending {
            self.restore_tab_mutes();
        } else if let Some(reason) = self.tab_solo.invalidated_before_ready.take() {
            self.on_tab_solo_invalidated(&reason);
        }
    }

    /// 新しいタブの一覧が来た。聞いているタブが閉じられたら、例外を止める。
    pub(super) fn tab_solo_tabs_changed(&mut self) {
        if self.tab_solo.phase == TabSoloPhase::Active
            && let Some(id) = self.tab_solo.tab.as_ref().map(|t| t.id)
            && self.tab_by_key(&tab_key(id)).is_none()
        {
            self.stop_tab_solo(None);
        }
    }

    /// 窓の側が拡張へ送った命令の番号(`track_tab_command` から)。例外の命令なら覚えて true。
    pub(super) fn tab_solo_track(&mut self, id: u64, op: &str) -> bool {
        match op {
            "solo-start" => self.tab_solo.start_id = Some(id),
            "solo-restore" => {
                self.tab_solo.restore_id = Some(id);
                self.tab_solo
                    .log
                    .push(format!("tab solo restore sent: command {id}"));
            }
            _ => return false,
        }
        true
    }

    /// 積んだワーカーへの頼みを送る(窓の側が、拡張への命令を送ったあとに呼ぶ)。
    pub fn flush_tab_solo_audio(&mut self, port: &mut dyn AudioPort) {
        for (op, browser, purpose) in std::mem::take(&mut self.tab_solo.audio_out) {
            let id = port.request(op, &browser);
            if purpose != Purpose::Ready {
                self.tab_solo.audio.insert(id, purpose);
            }
        }
        if std::mem::take(&mut self.run_next_later) {
            let now = self.clock;
            self.run_tab_solo_next(port, now);
        }
    }

    /// 拡張の返事。例外の命令の返事なら扱って Some(窓の側は、ふつうのタブの返事として扱わない)。
    pub fn tab_solo_result(
        &mut self,
        id: u64,
        ok: bool,
        error: &str,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Option<Vec<Effect>> {
        if self.tab_solo.start_id == Some(id) {
            self.tab_solo.start_id = None;
            self.on_prepared(ok, error, port, now);
        } else if self.tab_solo.restore_id == Some(id) {
            self.tab_solo.restore_id = None;
            let line = format!("tab solo restore result: command {id} ok={ok} error={error}");
            self.tab_solo.log.push(line);
            self.on_restored(ok, error, port, now);
        } else {
            return None;
        }
        self.status = self.compose_status(port);
        self.clamp_scroll();
        Some(vec![Effect::Redraw])
    }

    /// ワーカーの結果。例外の頼みの結果なら扱って Some。期限を過ぎた(Pending)は取り消しではないので待ち続ける。
    pub(super) fn tab_solo_audio_result(
        &mut self,
        id: u64,
        status: CommandStatus,
        error: &str,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Option<Vec<Effect>> {
        if !self.tab_solo.audio.contains_key(&id) {
            return None;
        }
        if status == CommandStatus::Pending {
            return Some(Vec::new());
        }
        let purpose = self.tab_solo.audio.remove(&id)?;
        let ok = status == CommandStatus::Done;
        match purpose {
            Purpose::Unmute => self.on_unmuted(ok, error),
            Purpose::Remute => self.on_remuted(ok, error),
            Purpose::Ready => {}
        }
        self.sync_solo_state(port);
        self.status = self.compose_status(port);
        let mut effects = self.apply_apps(port.apps());
        if std::mem::take(&mut self.run_next_later) {
            effects.extend(self.run_tab_solo_next(port, now));
        }
        effects.push(Effect::Redraw);
        Some(effects)
    }

    /// 拡張がほかのタブを黙らせた(または断った)。
    fn on_prepared(&mut self, ok: bool, error: &str, port: &mut dyn AudioPort, now: Instant) {
        if !ok {
            let text = format!("タブのミュートを確認できません: {error}");
            self.tab_solo_note(&text);
            self.tab_solo.error = text;
            if error.contains("rollback pending") {
                self.set_tab_solo_phase(TabSoloPhase::RestorePending);
                return;
            }
            self.set_tab_solo_phase(TabSoloPhase::Idle);
            self.tab_solo.tab = None;
            self.tab_solo.browser = None;
            self.run_tab_solo_next(port, now);
            return;
        }
        if self.tab_solo.stop_requested {
            self.set_tab_solo_phase(TabSoloPhase::RestorePending);
            self.restore_tab_mutes(); // ブラウザはまだ黙ったまま
            return;
        }
        let asked = self.tab_solo.tab.clone();
        let current = asked.as_ref().and_then(|t| self.tab_by_key(&tab_key(t.id)));
        if current
            .zip(asked.as_ref())
            .is_none_or(|(c, a)| c.target != a.target)
        {
            // 準備の間に、タブの中の動画が替わった・タブが閉じられた
            self.tab_solo_note("対象タブが変わったため、ミュートを戻します");
            self.set_tab_solo_phase(TabSoloPhase::RestorePending);
            self.restore_tab_mutes();
            return;
        }
        self.queue_tab_mute(false, Purpose::Unmute);
    }

    /// ワーカーがブラウザのミュートを外した(または外せなかった)。
    fn on_unmuted(&mut self, done: bool, why: &str) {
        if done {
            self.set_tab_solo_phase(TabSoloPhase::Active);
            self.tab_solo.error.clear();
            self.tab_solo_note("このタブだけを聞いています");
            if self.tab_solo.stop_requested {
                self.stop_tab_solo(None);
            }
        } else {
            let text = format!("ブラウザの解除を確認できません: {why}");
            self.tab_solo_note(&text);
            self.tab_solo.error = text;
            self.set_tab_solo_phase(TabSoloPhase::Active); // 結果が分からなくても、先に黙らせ直す
            self.stop_tab_solo(None);
        }
    }

    /// ワーカーがブラウザを黙らせ直した(または確かめられなかった)。
    fn on_remuted(&mut self, ok: bool, error: &str) {
        if !ok {
            self.set_tab_solo_phase(TabSoloPhase::Active);
            self.tab_solo.next = None;
            let text = format!("ブラウザを黙らせたことを確認できません: {error}");
            self.tab_solo_note(&text);
            self.tab_solo.error = text;
            self.tab_solo.failed = Some(error.to_owned());
            return;
        }
        self.set_tab_solo_phase(TabSoloPhase::RestorePending);
        self.restore_tab_mutes();
    }

    /// 拡張がタブのミュートを戻した(または戻せなかった)。
    fn on_restored(&mut self, ok: bool, error: &str, port: &mut dyn AudioPort, now: Instant) {
        if !ok {
            self.set_tab_solo_phase(TabSoloPhase::RestorePending);
            self.tab_solo.next = None; // 失敗した続き(終了など)は、後の再試行で実行しない
            let text = format!("タブのミュート復元を確認できません: {error}");
            self.tab_solo_note(&text);
            self.tab_solo.error = text;
            self.tab_solo.failed = Some(error.to_owned());
            return;
        }
        self.tab_solo_note("タブのミュートを復元しました");
        if let Some(browser) = self.tab_solo.browser.clone() {
            let generation = self.tab_solo.generation;
            self.tab_solo
                .audio_out
                .push((Op::TabReady(generation), browser, Purpose::Ready));
        }
        self.tab_solo.error.clear();
        self.set_tab_solo_phase(TabSoloPhase::Idle);
        self.tab_solo.tab = None;
        self.tab_solo.browser = None;
        if self.tab_solo.next.is_none() && self.solo_endpoint_moved() {
            // 出力先が替わって止めた例外の戻しが、一度失敗して続き(解除)を捨てた後に、つなぎ直しで成功した。
            // 同じ変化では自動の解除を繰り返さないので、ここで判断し直す(11/24 査読 F2)。
            self.tab_solo
                .log
                .push("tab solo restored after failure: endpoint still moved, unsolo".to_owned());
            self.tab_solo.next = Some(Next::Unsolo);
        }
        self.run_tab_solo_next(port, now);
    }

    /// 止めたあとの続きを実行する。
    fn run_tab_solo_next(&mut self, port: &mut dyn AudioPort, now: Instant) -> Vec<Effect> {
        self.flush_pending_audio_first(port);
        let Some(next) = self.tab_solo.next.take() else {
            return Vec::new();
        };
        match next {
            Next::Solo(key) => match self.rows.iter().position(|r| r.key == key) {
                Some(i) => self.toggle_solo(i, port, now),
                None => Vec::new(),
            },
            Next::Unsolo => {
                self.unsolo(port, now);
                vec![Effect::Redraw]
            }
            Next::Device(key) => self.choose_device_key(key, port, now),
            Next::UnmuteForTab(key) => {
                if self.solo_key.is_some() {
                    self.unmute_quiet_browser_for_tab(&key);
                }
                vec![Effect::Redraw]
            }
            Next::Quit => {
                self.quit_ready = true;
                vec![Effect::Redraw]
            }
        }
    }

    /// 続きより前に積んだワーカーへの頼み(「戻し終えた」など)を、先に送る(順番を守る)。
    fn flush_pending_audio_first(&mut self, port: &mut dyn AudioPort) {
        for (op, browser, purpose) in std::mem::take(&mut self.tab_solo.audio_out) {
            let id = port.request(op, &browser);
            if purpose != Purpose::Ready {
                self.tab_solo.audio.insert(id, purpose);
            }
        }
    }
}

/// タブを選ばずに戻しを頼むときの、空のタブ(拡張へは番号 0 だけを送る)。
fn placeholder_tab(id: i64) -> TabInfo {
    TabInfo {
        id,
        window_id: 0,
        index: 0,
        title: String::new(),
        favicon: String::new(),
        audible: false,
        muted: false,
        discarded: false,
        frozen: false,
        target: None,
        kept: false,
        diag: None,
    }
}
