//! ペインのタブの行(段階1c-2。SPEC §4・§5)。Python 版 `pane.py` の `TabRow`・`set_tabs`・`_sync_tab_rows`・
//! `_on_activate`・`_flush_tab_volumes`・`toggle_collapsed` などにあたる。
//!
//! - タブの行は、ブラウザ(Helium)の行の下に、窓とタブの並び順で入れ子にする。ブラウザの音声セッションがまだ
//!   無ければ、タブの情報だけで仮の親の行を作る(音量は操作できない)。
//! - 音量バーは選んだ要素だけに効き、ミュートはタブ全体に効く。
//! - 拡張への命令は、ペインが直接は送らない。`TabCommand` として積み、窓の側が `take_tab_commands` で取り出して
//!   拡張へ送り、返ってきた番号を `track_tab_command` で知らせる(音声の `Effect` と同じ考え)。
//! - 開いている間は並び替えない。消えたタブの行は「状態未取得」で残し、開き直すと無くなる。

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use super::playback::{PlayRow, Playback};
use super::{Effect, OpKind, Pane, PaneRow, percent_f64};
use crate::audio::AppInfo;
use crate::bridge::{ERR_PROTO, TabInfo, Target};

pub const TAB_PREFIX: &str = "tab:";
/// 音声セッションがまだ無いブラウザのための、仮の親の行。
pub const BROWSER_SYNTHETIC_KEY: &str = "browser:helium";
pub const TAB_GONE_BADGE: &str = "状態未取得";
/// タブの音量を動かした後、拡張から来た値でバーを上書きしない時間(Python 版の LOCAL_HOLD_S)。
pub const LOCAL_HOLD: Duration = Duration::from_millis(800);
/// タブの音量の命令をまとめる間隔(最後の値だけ送る。Python 版の TAB_SEND_MS)。
pub const TAB_SEND: Duration = Duration::from_millis(60);
/// 返事を待つ命令を覚えておく上限(返事は期限切れでも必ず来るはずだが、溜まらないように)。
const MAX_TRACKED: usize = 500;

pub fn tab_key(id: i64) -> String {
    format!("{TAB_PREFIX}{id}")
}

/// Helium の行か(Python 版の `is_browser_app`)。
pub fn is_browser(name: &str, exe: &str) -> bool {
    name.to_lowercase().contains("helium") || exe.to_lowercase().contains("\\helium\\")
}

/// 拡張から返った失敗の理由を、行の下に出す文にする(Python 版の `failure_message` のタブの分。SPEC §5)。
pub fn failure_message(op: &str, error: &str) -> String {
    match error {
        "NotAllowedError" | "not playing" => {
            "再生を拒否されました。題名を押して、タブで再生してください".to_owned()
        }
        "still frozen" => {
            "タブを起こせませんでした。タブへ移動(Enter)して起こしてください".to_owned()
        }
        "no response" | "timeout" => {
            "タブから応答がありません(凍結中かも)。題名を押すとタブへ移動します".to_owned()
        }
        "stale" | "gone" => "ページが変わりました。最新の状態を取り直します".to_owned(),
        "discarded" => "タブが休止中です。題名を押すと起こします".to_owned(),
        "not seekable" => "この動画はシークできません".to_owned(),
        "disconnected" | "send failed" | "not started" => "拡張とつながっていません".to_owned(),
        _ => {
            let what = match op {
                "play" => "再生",
                "pause" => "一時停止",
                "seek" => "シーク",
                "volume" => "音量",
                "mute" => "ミュート",
                _ => "操作",
            };
            format!("{what}に失敗しました({error})")
        }
    }
}

/// タブの行が持つもの。
#[derive(Debug, Clone, PartialEq)]
pub struct TabRow {
    /// 拡張から届いた最新の状態(消えたら最後に分かっていた状態)。
    pub info: TabInfo,
    /// これより前は、拡張から来た音量でバーを上書きしない(押しっぱなしの最中に古い知らせで巻き戻らない)。
    hold_until: Option<Instant>,
    /// 音量バーを掴んだときの操作対象。掴んでいる間は対象を固定する(SPEC §5)。
    grabbed: Option<Target>,
}

/// 拡張へ送ってほしい命令。
#[derive(Debug, Clone, PartialEq)]
pub enum TabOp {
    Volume(f64),
    Mute(bool),
    Activate,
    /// true なら再生、false なら一時停止(段階1d)。
    Play(bool),
    /// 秒。`relative` なら今の位置から(段階1d)。
    Seek {
        value: f64,
        relative: bool,
    },
    /// ほかのタブを黙らせて、このタブだけを聞く準備(段階2e。拡張の soloTabStart)。
    SoloStart,
    /// タブのミュートを戻す(段階2e。拡張の soloTabRestore。0 なら選んだタブなし)。
    SoloRestore(i64),
}

impl TabOp {
    pub fn name(&self) -> &'static str {
        match self {
            TabOp::Volume(_) => "volume",
            TabOp::Mute(_) => "mute",
            TabOp::Activate => "activate",
            TabOp::Play(true) => "play",
            TabOp::Play(false) => "pause",
            TabOp::Seek { .. } => "seek",
            TabOp::SoloStart => "solo-start",
            TabOp::SoloRestore(_) => "solo-restore",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabCommand {
    /// 行の key(`tab:7`)。
    pub key: String,
    /// 送り先のタブ(音量なら、掴んでいる動画に差し替えたもの)。
    pub tab: TabInfo,
    pub op: TabOp,
}

/// ペインが持つ、タブまわりの状態。
#[derive(Debug, Default)]
pub(super) struct TabsState {
    /// 拡張から届いた最新の一覧(閉じている間も覚えておく)。
    list: Vec<TabInfo>,
    /// 拡張との通信があるか(待ち受けられなければ、タブの行も接続の表示も出さない)。
    enabled: bool,
    pub(super) connected: bool,
    pub(super) protocol_ok: Option<bool>,
    /// タブの行を畳んでいる(Tab)。開き直しても覚えている。
    collapsed: bool,
    /// 送る前の音量(行 → 0〜1)。TAB_SEND ごとに最後の値だけ送る。
    volumes: BTreeMap<String, f64>,
    pub(super) send_at: Option<Instant>,
    pub(super) out: Vec<TabCommand>,
    /// 溜めている相対シーク(行 → 秒の合計)と、次にまとめて送る時刻(段階1d)。
    pub(super) seeks: BTreeMap<String, f64>,
    pub(super) seek_send_at: Option<Instant>,
    /// 返事を待っている命令(番号 → (行, 命令の種類))。
    sent: HashMap<u64, (String, &'static str)>,
    /// タブへ移動の返事を待っている。待っている間は、勝手に閉じない・二重に移動しない。
    pub(super) activating: bool,
}

impl Pane {
    /// 拡張との通信を使う(待ち受けを始めたら、窓の側が呼ぶ)。
    pub fn set_tabs_enabled(&mut self, on: bool) {
        self.tabs.enabled = on;
    }

    /// タイトルの右に出す接続の状態(通信が無ければ None)。
    pub fn ext_status(&self) -> Option<&'static str> {
        if !self.tabs.enabled {
            None
        } else if self.tabs.connected && self.tabs.protocol_ok == Some(false) {
            Some(ERR_PROTO)
        } else if self.tabs.connected {
            Some("拡張: 接続中")
        } else {
            Some("拡張: 未接続")
        }
    }

    pub fn set_connected(&mut self, connected: bool) -> Vec<Effect> {
        self.tabs.connected = connected;
        self.tab_solo_connection_changed(); // 切れたら例外を止める(段階2e)
        vec![Effect::Redraw]
    }

    /// hello で版が分かった(None は「まだ」)。一致したら、残っていたタブの戻しを送る(段階2e)。
    /// つながっただけ(hello の前)では送らない(断られる: 11/20 PC-A の C1)。
    pub fn set_protocol_ok(&mut self, ok: Option<bool>) -> Vec<Effect> {
        self.tabs.protocol_ok = ok;
        self.tab_solo_connection_changed();
        vec![Effect::Redraw]
    }

    /// 拡張から最新のタブが来た。開いていれば行をその場で更新する(並び替えない)。
    pub fn set_tabs(&mut self, tabs: Vec<TabInfo>, now: Instant) -> Vec<Effect> {
        self.clock = now;
        self.tabs.list = tabs;
        self.tab_solo_tabs_changed(); // 聞いているタブが閉じられたら、例外を止める(段階2e)
        if self.is_open() {
            self.sync_tab_rows(now);
            self.apply_solo_look(); // 新しいタブの行も、黙っているブラウザと一緒に薄くする
            return vec![Effect::Redraw];
        }
        Vec::new()
    }

    pub(super) fn tab_by_key(&self, key: &str) -> Option<&TabInfo> {
        let id: i64 = key.strip_prefix(TAB_PREFIX)?.parse().ok()?;
        self.tabs.list.iter().find(|t| t.id == id)
    }

    pub fn collapsed(&self) -> bool {
        self.tabs.collapsed
    }

    /// タブの行を作るか(通信があって、タブが1つでもある)。開いたときの並びに使う。
    pub(super) fn tabs_have_rows(&self) -> bool {
        self.tabs.enabled && !self.tabs.list.is_empty()
    }

    /// Tab: タブの行を畳む・開く。隠れた行を選んだままにしない(上へ = 親のブラウザの行へ)。
    pub(super) fn toggle_collapsed(&mut self) {
        self.tabs.collapsed = !self.tabs.collapsed;
        if self.is_hidden(self.sel) {
            self.move_selection(-1);
        }
        self.clamp_scroll();
        self.ensure_visible();
    }

    /// 見えている行だけをたどって、選んでいる行を動かす。見えている行が無ければ動かさない。
    pub(super) fn move_selection(&mut self, step: i32) {
        let mut i = self.sel as i64;
        loop {
            i += step as i64;
            if i < 0 || i >= self.rows.len() as i64 {
                break;
            }
            if !self.is_hidden(i as usize) {
                self.sel = i as usize;
                break;
            }
        }
        self.ensure_visible();
    }

    /// 開いているときと、開くときの作り直しで呼ぶ。今ある行は更新し、無くなったタブは「状態未取得」に、
    /// 新しいタブは親の行の下の最後に足す(開いている間は並び替えない)。
    pub(super) fn sync_tab_rows(&mut self, now: Instant) {
        if !self.tabs.enabled {
            return;
        }
        for i in 0..self.rows.len() {
            let Some(tab) = self.rows[i].tab.as_ref() else {
                continue;
            };
            let id = tab.info.id;
            match self.tabs.list.iter().find(|t| t.id == id).cloned() {
                Some(info) => self.update_tab_row(i, info, now),
                None => self.rows[i].gone = true, // 最後に分かっていたミュートなどは残す(作らない)
            }
        }
        let mut new: Vec<TabInfo> = self
            .tabs
            .list
            .iter()
            .filter(|t| !self.rows.iter().any(|r| r.key == tab_key(t.id)))
            .cloned()
            .collect();
        new.sort_by_key(|t| (t.window_id, t.index));
        for tab in new {
            self.insert_tab_row(tab, now);
        }
        if self.is_hidden(self.sel) {
            self.move_selection(-1);
        }
        self.clamp_scroll();
    }

    fn update_tab_row(&mut self, index: usize, info: TabInfo, now: Instant) {
        let row = &mut self.rows[index];
        let Some(tab) = row.tab.as_mut() else {
            return;
        };
        // 自分で動かした直後と、操作できる動画が無いときは、バーの値を変えない。
        let held = tab.hold_until.is_some_and(|h| now < h);
        if !held && let Some(t) = &info.target {
            row.volume = percent_f64(t.volume);
        }
        row.name = tab_title(&info);
        row.muted = info.muted;
        row.active = info.audible;
        row.gone = false;
        // 再生バー: 操作できる動画があれば出す(同じ行の続きなら、時計を引き継ぐ)。
        row.play = match (row.play.take(), Playback::from_tab(&info)) {
            (Some(mut play), Some(pb)) => {
                play.update(pb, now);
                Some(play)
            }
            (None, Some(pb)) => Some(PlayRow::new(pb, now)),
            (_, None) => None,
        };
        tab.info = info;
    }

    fn insert_tab_row(&mut self, info: TabInfo, now: Instant) {
        let Some(parent) = self.browser_index(true) else {
            return;
        };
        let mut last = parent;
        while self.rows.get(last + 1).is_some_and(PaneRow::is_tab) {
            last += 1;
        }
        let at = last + 1;
        let mut row = PaneRow {
            key: tab_key(info.id),
            name: tab_title(&info),
            volume: info.target.as_ref().map_or(0, |t| percent_f64(t.volume)),
            muted: info.muted,
            active: info.audible,
            is_system: false,
            exe: String::new(),
            ids: Default::default(),
            gone: false,
            note: None,
            level: 0.0,
            wheel_acc: 0,
            play: Playback::from_tab(&info).map(|pb| PlayRow::new(pb, now)),
            is_group: false,
            silent: false,
            device: None,
            devices_open: false,
            dimmed: false,
            tab: Some(TabRow {
                info,
                hold_until: None,
                grabbed: None,
            }),
        };
        // 畳んだ組の中のブラウザなら、タブも一緒に畳む。
        row.silent = self.rows[parent].silent;
        self.insert_row(at, row);
        if parent < self.loud_end {
            self.loud_end += 1; // 鳴っている組の中のブラウザなら、タブも組の中
        }
    }

    /// 行を足す。選んでいる行は変えない。
    fn insert_row(&mut self, at: usize, row: PaneRow) {
        let had_rows = !self.rows.is_empty();
        self.rows.insert(at, row);
        if had_rows && at <= self.sel {
            self.sel += 1;
        }
    }

    /// タブの親になるブラウザの行。無ければ(`create` なら)仮の親を鳴っている組の最後に作る。
    fn browser_index(&mut self, create: bool) -> Option<usize> {
        let real = self.rows.iter().position(|r| {
            !r.is_tab() && r.key != BROWSER_SYNTHETIC_KEY && is_browser(&r.name, &r.exe)
        });
        if let Some(i) = real.or_else(|| {
            self.rows
                .iter()
                .position(|r| r.key == BROWSER_SYNTHETIC_KEY)
        }) {
            return Some(i);
        }
        if !create {
            return None;
        }
        // 音声セッションがまだ無いブラウザ: タブの情報だけで親の行を作る(SPEC §4、sol#11)。音量は操作できない。
        let mut row = PaneRow::from_app(&AppInfo {
            key: BROWSER_SYNTHETIC_KEY.to_owned(),
            name: "Helium".to_owned(),
            exe: String::new(),
            volume: 0.0,
            muted: false,
            active: false,
            session_count: 0,
            is_system: false,
            ids: Default::default(),
        });
        row.gone = true;
        let at = self.loud_end;
        self.insert_row(at, row);
        self.loud_end += 1;
        Some(at)
    }

    /// 仮の親の場所を、本物のブラウザの行が引き継ぐ。引き継いだら true。
    pub(super) fn replace_browser_parent(&mut self, app: &AppInfo) -> bool {
        if !is_browser(&app.name, &app.exe) {
            return false;
        }
        let Some(i) = self
            .rows
            .iter()
            .position(|r| r.key == BROWSER_SYNTHETIC_KEY)
        else {
            return false;
        };
        // 場所・選択・「鳴っていない」組の中かは引き継ぐ。タブの例外が仮の親を指していたら、本物へ付け替える
        // (Python 版の `_replace_browser_parent`。段階2f で test_quit_browser を移して足した)。
        let silent = self.rows[i].silent;
        let mut row = PaneRow::from_app(app);
        row.silent = silent;
        self.rows[i] = row;
        self.tab_solo_browser_renamed(BROWSER_SYNTHETIC_KEY, &app.key);
        true
    }

    /// タブへ移動するとき、前面に出す許可を渡すブラウザの exe(仮の親なら None)。
    pub fn browser_exe(&self) -> Option<&str> {
        self.rows
            .iter()
            .find(|r| !r.is_tab() && r.key != BROWSER_SYNTHETIC_KEY && is_browser(&r.name, &r.exe))
            .map(|r| r.exe.as_str())
            .filter(|e| !e.is_empty())
    }

    /// タブの音量。バーはすぐ動かし、命令は TAB_SEND ごとに最後の値だけ送る(押しっぱなし・ホイールで続けて来る)。
    pub(super) fn set_tab_volume(&mut self, index: usize, value: i32, now: Instant) {
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if !row.volume_usable() || row.volume == value {
            return;
        }
        row.volume = value;
        if let Some(tab) = row.tab.as_mut() {
            tab.hold_until = Some(now + LOCAL_HOLD);
        }
        let key = row.key.clone();
        self.tabs.volumes.insert(key, value as f64 / 100.0);
        if self.tabs.send_at.is_none() {
            self.tabs.send_at = Some(now + TAB_SEND);
        }
    }

    /// 溜めた音量を送る時刻なら、命令にする(tick から)。
    pub(super) fn flush_tab_volumes(&mut self, now: Instant) {
        if !self.tabs.send_at.is_some_and(|t| now >= t) {
            return;
        }
        self.tabs.send_at = None;
        for (key, value) in std::mem::take(&mut self.tabs.volumes) {
            let Some(info) = self.tab_by_key(&key).cloned() else {
                continue;
            };
            if info.discarded {
                continue;
            }
            // 掴んでいる間に操作対象の動画が変わったら、掴んだときの動画へ送り続ける(SPEC §5)。
            let grabbed = self
                .rows
                .iter()
                .find(|r| r.key == key)
                .and_then(|r| r.tab.as_ref())
                .and_then(|t| t.grabbed.clone());
            let target = grabbed.or_else(|| info.target.clone());
            if target.is_none() {
                continue;
            }
            self.tabs.out.push(TabCommand {
                key,
                tab: TabInfo { target, ..info },
                op: TabOp::Volume(value),
            });
        }
    }

    /// タブのミュート(タブ全体に効く)。表示はすぐ変え、次のタブの知らせで本当の値に直る。
    pub(super) fn toggle_tab_mute(&mut self, index: usize) {
        let Some(key) = self.rows.get(index).map(|r| r.key.clone()) else {
            return;
        };
        let Some(info) = self.tab_by_key(&key).cloned() else {
            return; // 消えたタブには送らない
        };
        let row = &mut self.rows[index];
        let target = !row.muted;
        row.muted = target;
        self.tabs.out.push(TabCommand {
            key,
            tab: info,
            op: TabOp::Mute(target),
        });
    }

    /// Enter・題名: そのタブへ移動する。結果が届いたらペインを閉じる(固定中は閉じない)。
    pub(super) fn activate_tab(&mut self, index: usize, _now: Instant) -> Vec<Effect> {
        let Some(key) = self
            .rows
            .get(index)
            .filter(|r| r.is_tab())
            .map(|r| r.key.clone())
        else {
            return Vec::new(); // アプリの行の Enter は 1c では何もしない
        };
        if self.tabs.activating {
            return Vec::new();
        }
        let Some(info) = self.tab_by_key(&key).cloned() else {
            return Vec::new();
        };
        self.tabs.activating = true;
        self.tabs.out.push(TabCommand {
            key,
            tab: info,
            op: TabOp::Activate,
        });
        vec![Effect::Redraw]
    }

    /// タブの行の題名を押した: 選んで、そのタブへ移動する(消えた行では何もしない)。
    pub fn click_title(&mut self, index: usize, now: Instant) -> Vec<Effect> {
        let mut effects = self.select(index);
        if self.rows.get(index).is_some_and(|r| !r.gone) {
            effects.extend(self.activate_tab(index, now));
        }
        effects
    }

    /// 掴んだときの動画を覚える。
    pub(super) fn grab_tab_target(&mut self, index: usize) {
        if let Some(tab) = self.rows.get_mut(index).and_then(|r| r.tab.as_mut()) {
            tab.grabbed = tab.info.target.clone();
        }
    }

    pub(super) fn release_tab_target(&mut self) {
        let Some(key) = self.dragging.clone() else {
            return;
        };
        if let Some(tab) = self
            .rows
            .iter_mut()
            .find(|r| r.key == key)
            .and_then(|r| r.tab.as_mut())
        {
            tab.grabbed = None;
        }
    }

    /// 送ってほしい命令を取り出す(窓の側が拡張へ送る)。
    pub fn take_tab_commands(&mut self) -> Vec<TabCommand> {
        std::mem::take(&mut self.tabs.out)
    }

    /// 送った命令の番号。返事が来たら `tab_result` で表示を直す。
    pub fn track_tab_command(&mut self, id: u64, key: &str, op: &'static str) {
        if self.tab_solo_track(id, op) {
            return; // タブの例外の命令(段階2e)は、例外の段階で扱う
        }
        if self.tabs.sent.len() >= MAX_TRACKED {
            let mut old: Vec<u64> = self.tabs.sent.keys().copied().collect();
            old.sort();
            for id in old.into_iter().take(MAX_TRACKED / 2) {
                self.tabs.sent.remove(&id);
            }
        }
        self.tabs.sent.insert(id, (key.to_owned(), op));
    }

    /// 送れなかったタブへ移動(通信が無い)。待ちを外す。
    pub fn cancel_activation(&mut self) {
        self.tabs.activating = false;
    }

    /// 拡張から返事が来た。失敗なら行の下に理由を出す(SPEC §5: 拒否を成功に見せない)。
    /// タブへ移動が成功したら、ペインを閉じる(固定中は閉じない)。
    pub fn tab_result(&mut self, id: u64, ok: bool, error: &str, now: Instant) -> Vec<Effect> {
        let Some((key, op)) = self.tabs.sent.remove(&id) else {
            return Vec::new();
        };
        let mut effects = vec![Effect::Redraw];
        if op == "activate" {
            self.tabs.activating = false;
            if ok {
                effects.extend(self.auto_close(now));
                return effects;
            }
        }
        if ok {
            if let Some(row) = self.rows.iter_mut().find(|r| r.key == key)
                && row
                    .note
                    .as_ref()
                    .is_some_and(|n| n.owner().0 == OpKind::Tab)
            {
                row.note = None;
            }
        } else {
            // アプリの行(SMTC)の失敗は、アプリ向けの言い方で(「タブ」とは言わない)。
            let text = if key.starts_with(TAB_PREFIX) {
                failure_message(op, error)
            } else {
                super::media::media_failure_message(op, error)
            };
            self.set_note(&key, &text, (OpKind::Tab, id), now);
            if op == "seek"
                && let Some(play) = self
                    .rows
                    .iter_mut()
                    .find(|r| r.key == key)
                    .and_then(|r| r.play.as_mut())
            {
                play.drop_hold(); // 送った値の表示をやめ、本当の位置に戻す
            }
            self.clamp_scroll();
        }
        effects
    }
}

fn tab_title(info: &TabInfo) -> String {
    if info.title.is_empty() {
        "(無題)".to_owned()
    } else {
        info.title.clone()
    }
}

#[cfg(test)]
mod tests;
