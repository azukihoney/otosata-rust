//! 行の再生バー(段階1d。SPEC §5)。Python 版 `pane.py` の `Playback`・`AppRow.set_playback`・`position`・
//! `hold_seek_at`・`_on_play`・`_on_seek`・`_flush_seeks` にあたる。
//!
//! 1d ではタブの行だけに出した(拡張から再生の状態が届く)。1e-3 で、SMTC と結び付いたアプリの行にも出す
//! (`pane/media.rs`)。再生・シークの命令は、タブなら拡張へ、アプリなら SMTC へ送る(`SeekTarget`)。
//!
//! - 再生位置は、知らせが来た時点の位置(`base_time`)から、手元の時計で進める。再生中で、拡張が
//!   「進んでいる見込み」(`advancing`)を false と言っていないときだけ進める。長さは超えない。
//! - 送っただけでは ▶/⏸ を変えない。拡張から本当の状態が届いてから変える(拒否を成功に見せない)。
//! - シークを送った直後 0.8 秒は、遅れて届いた古い位置でバーを巻き戻さない。失敗したら本当の位置へ戻す。
//! - Shift+←→ は押しっぱなしで続けて来るので、最初の1回はすぐ送り、そのあとは 300ms ごとにまとめて送る
//!   (1回ずつ送ると、YouTube の読み込みが詰まって再生が遅れた: 11/19 ユーザー報告)。

use std::time::{Duration, Instant};

use super::tabs::{LOCAL_HOLD, TabCommand, TabOp};
use super::{Effect, Pane};
use crate::bridge::{MediaLength, TabInfo};

/// シークの送り先。
enum SeekTarget {
    /// タブ(拡張へ。相対のまま送れる)。
    Tab(TabInfo),
    /// SMTC と結び付いたアプリ(絶対の位置しか送れない)。
    Media,
}

/// Shift+←→ の1回ぶん(秒)。
pub const SEEK_KEY: f64 = 10.0;
/// Shift+←→ の押しっぱなし: 最初の1回はすぐ送り、その後はこの間隔で溜まった分をまとめて送る。
pub const SEEK_SEND: Duration = Duration::from_millis(300);
pub const SEEK_CHANGED_NOTE: &str = "再生しているものが変わったので、シークを取り消しました";

/// 行の再生バーに出す状態(知らせ1回ぶん)。
#[derive(Debug, Clone, PartialEq)]
pub struct Playback {
    pub playing: bool,
    /// 知らせが来た時点の再生位置(秒)。
    pub position: f64,
    pub duration: MediaLength,
    pub seekable: bool,
    /// 再生・シークの命令を送れるか(休止中のタブなどは false)。
    pub enabled: bool,
    /// 再生しているものの識別子。シークバーを掴んでいる間に変わったら、シークを取り消す。
    pub ident: String,
    /// 表示時刻の補間だけを止める(記号・操作は playing に従う)。None は古い拡張。
    pub advancing: Option<bool>,
}

impl Playback {
    /// タブの状態から(操作できる動画が無ければ None = 再生バーを出さない)。
    pub fn from_tab(info: &TabInfo) -> Option<Self> {
        let t = info.target.as_ref()?;
        Some(Playback {
            playing: !t.paused,
            position: t.current_time,
            duration: t.duration,
            seekable: t.seekable,
            enabled: !info.discarded,
            ident: format!("{}:{}:{}", t.frame_id, t.gen_id, t.eid),
            advancing: t.advancing,
        })
    }

    pub(super) fn known_duration(&self) -> Option<f64> {
        match self.duration {
            MediaLength::Seconds(d) => Some(d),
            _ => None,
        }
    }
}

/// 行が持つ再生バーの状態。
#[derive(Debug, Clone, PartialEq)]
pub struct PlayRow {
    pub pb: Playback,
    /// 最後に分かった再生位置(秒)と、それが分かった時刻。
    base_time: f64,
    base_at: Instant,
    /// これより前は、外から来た再生位置でバーを上書きしない(シークを送った直後)。
    hold_until: Option<Instant>,
    /// 送った値で表示している。次の知らせ(同じ標本でも)で、本当の位置に合わせ直す。
    needs_sync: bool,
    /// シークバーを掴んでいる: (掴んだときの ident, 行き先の秒)。
    drag: Option<(String, f64)>,
    /// 最後に描いた位置(秒の整数)。変わったときだけ描き直す。
    shown: i64,
}

impl PlayRow {
    pub fn new(pb: Playback, now: Instant) -> Self {
        let base_time = pb.position;
        PlayRow {
            pb,
            base_time,
            base_at: now,
            hold_until: None,
            needs_sync: false,
            drag: None,
            shown: base_time as i64,
        }
    }

    /// ▶ と ⏸ のどちらを出すか(⏸ = 再生中)。休止中のタブは ▶。
    pub fn playing(&self) -> bool {
        self.pb.enabled && self.pb.playing
    }

    /// 新しい知らせ。同じ標本が届き直しただけなら、時計を合わせ直さない(表示がガタつかないように)。
    pub fn update(&mut self, pb: Playback, now: Instant) {
        let same = self.pb.ident == pb.ident
            && self.pb.position == pb.position
            && self.pb.playing == pb.playing
            && self.pb.advancing == pb.advancing
            && self.pb.enabled == pb.enabled;
        let held = self.hold_until.is_some_and(|h| now < h) || self.drag.is_some();
        if !held {
            if !same || self.needs_sync {
                self.base_time = pb.position;
                self.base_at = now;
            }
            self.needs_sync = false;
        }
        self.pb = pb;
    }

    /// いまの再生位置の見込み(秒)。掴んでいる間は行き先。
    pub fn position(&self, now: Instant) -> f64 {
        if let Some((_, dest)) = &self.drag {
            return *dest;
        }
        let advance = self.playing() && self.pb.advancing != Some(false);
        let elapsed = if advance {
            now.saturating_duration_since(self.base_at).as_secs_f64()
        } else {
            0.0
        };
        let mut p = self.base_time + elapsed;
        if let Some(d) = self.pb.known_duration() {
            p = p.min(d);
        }
        p.max(0.0)
    }

    /// シークできるか(長さが分かっていて、シークを受け付けて、命令を送れる)。
    pub fn can_seek(&self, gone: bool) -> bool {
        !gone && self.pb.enabled && self.pb.seekable && self.pb.known_duration().is_some()
    }

    /// シークを送った直後: 少しの間は送った値を正とする。
    fn hold_at(&mut self, seconds: f64, now: Instant) {
        self.hold_until = Some(now + LOCAL_HOLD);
        self.needs_sync = true;
        self.base_time = seconds.max(0.0);
        self.base_at = now;
    }

    /// シークが失敗した: 送った値の表示をやめ、次の知らせで本当の位置に戻す。
    pub(super) fn drop_hold(&mut self) {
        self.hold_until = None;
    }

    /// シークバーの左端からの割合(0〜1000)を秒にする。
    pub fn seconds_at(&self, permille: i32) -> Option<f64> {
        let d = self.pb.known_duration()?;
        Some(d * permille.clamp(0, 1000) as f64 / 1000.0)
    }

    /// 描き直しが要るか(表示の秒が変わった)。
    fn advance_shown(&mut self, now: Instant) -> bool {
        let s = self.position(now) as i64;
        let changed = s != self.shown;
        self.shown = s;
        changed
    }
}

/// 再生位置の表示。1時間を超えたら h:mm:ss(Python 版の `fmt_time`)。
pub fn fmt_time(sec: f64) -> String {
    let s = sec.max(0.0) as i64;
    let (h, m, s) = (s / 3600, s % 3600 / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

impl Pane {
    /// 描くときの時刻(最後に tick などで受け取った時刻)。再生位置の見込みに使う。
    pub fn clock(&self) -> Instant {
        self.clock
    }

    /// 開いている間、表示の秒が変わった再生バーがあれば true(tick から)。
    pub(super) fn tick_playback(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for row in &mut self.rows {
            if let Some(play) = row.play.as_mut() {
                changed |= play.advance_shown(now);
            }
        }
        changed
    }

    /// Space・▶: 再生/一時停止。向きは拡張から届いた本当の状態(paused)で決める。表示は知らせが来てから変わる。
    /// 休止中のタブは中身が無いので、起こす(タブへ移動)。
    pub fn toggle_play(&mut self, index: usize, now: Instant) -> Vec<Effect> {
        let Some(row) = self.rows.get(index) else {
            return Vec::new();
        };
        if !row.is_tab() {
            return self.toggle_media(index); // SMTC と結び付いたアプリの行(1e-3)
        }
        if row.gone {
            return Vec::new();
        }
        let key = row.key.clone();
        let Some(info) = self.tab_by_key(&key).cloned() else {
            return Vec::new();
        };
        if info.discarded {
            return self.activate_tab(index, now);
        }
        let Some(target) = info.target.as_ref() else {
            return Vec::new();
        };
        let play = target.paused;
        self.tabs.out.push(TabCommand {
            key,
            tab: info,
            op: TabOp::Play(play),
        });
        vec![Effect::Redraw]
    }

    /// シークを送れる行なら、その送り先。
    fn seek_target(&self, key: &str) -> Option<SeekTarget> {
        let row = self.rows.iter().find(|r| r.key == key)?;
        if !row.play.as_ref().is_some_and(|p| p.can_seek(row.gone)) {
            return None;
        }
        if row.is_tab() {
            Some(SeekTarget::Tab(self.tab_by_key(key)?.clone()))
        } else {
            self.media_bound(key).map(|_| SeekTarget::Media)
        }
    }

    /// Shift+←→: 今の位置から seconds 秒。表示はすぐ動かし、命令はまとめて送る。
    pub(super) fn seek_relative(&mut self, index: usize, seconds: f64, now: Instant) {
        let Some(key) = self.rows.get(index).map(|r| r.key.clone()) else {
            return;
        };
        if self.seek_target(&key).is_none() {
            return;
        }
        if let Some(play) = self.rows[index].play.as_mut() {
            let mut dest = (play.position(now) + seconds).max(0.0);
            if let Some(d) = play.pb.known_duration() {
                dest = dest.min(d);
            }
            play.hold_at(dest, now);
        }
        *self.tabs.seeks.entry(key).or_insert(0.0) += seconds;
        if self.tabs.seek_send_at.is_none() {
            self.flush_seeks(now); // 最初の1回はすぐ
        }
    }

    /// 溜めた相対シークを送る。送ったものがあれば、次は SEEK_SEND 後(続けて来る間はまとめる)。
    pub(super) fn flush_seeks(&mut self, now: Instant) {
        let pending = std::mem::take(&mut self.tabs.seeks);
        self.tabs.seek_send_at = (!pending.is_empty()).then_some(now + SEEK_SEND);
        for (key, delta) in pending {
            match self.seek_target(&key) {
                // タブは、足し合わせた量を相対で送る。
                Some(SeekTarget::Tab(info)) => self.tabs.out.push(TabCommand {
                    key,
                    tab: info,
                    op: TabOp::Seek {
                        value: delta,
                        relative: true,
                    },
                }),
                // SMTC は絶対の位置しか受け付けないので、表示している行き先を送る。
                Some(SeekTarget::Media) => {
                    let dest = self
                        .rows
                        .iter()
                        .find(|r| r.key == key)
                        .and_then(|r| r.play.as_ref())
                        .map(|p| p.position(now));
                    if let Some(dest) = dest {
                        self.push_media_seek(&key, dest);
                    }
                }
                None => {}
            }
        }
    }

    /// tick から: まとめて送る時刻になったら送る。
    pub(super) fn tick_seeks(&mut self, now: Instant) {
        if self.tabs.seek_send_at.is_some_and(|t| now >= t) {
            self.flush_seeks(now);
        }
    }

    /// シークバーを押した(押した位置を行き先にする。離したときに1回だけ送る)。
    pub fn seek_drag_start(&mut self, index: usize, permille: i32, _now: Instant) -> Vec<Effect> {
        let Some(row) = self.rows.get_mut(index) else {
            return Vec::new();
        };
        let gone = row.gone;
        let key = row.key.clone();
        let Some(play) = row.play.as_mut() else {
            return Vec::new();
        };
        if !play.can_seek(gone) {
            return Vec::new();
        }
        let Some(dest) = play.seconds_at(permille) else {
            return Vec::new();
        };
        play.drag = Some((play.pb.ident.clone(), dest));
        self.seek_dragging = Some(key);
        vec![Effect::Redraw]
    }

    pub fn seek_drag_move(&mut self, permille: i32) -> Vec<Effect> {
        let Some(play) = self.seek_drag_row() else {
            return Vec::new();
        };
        if let (Some(dest), Some(drag)) = (play.seconds_at(permille), play.drag.as_mut()) {
            drag.1 = dest;
        }
        vec![Effect::Redraw]
    }

    /// 離した: 掴んでいる間に再生しているものが変わっていなければ、行き先へ送る(絶対位置)。
    pub fn seek_drag_end(&mut self, now: Instant) -> Vec<Effect> {
        let Some(key) = self.seek_dragging.take() else {
            return Vec::new();
        };
        let Some(index) = self.rows.iter().position(|r| r.key == key) else {
            return Vec::new();
        };
        let gone = self.rows[index].gone;
        let Some(play) = self.rows[index].play.as_mut() else {
            return Vec::new();
        };
        let Some((grabbed, dest)) = play.drag.take() else {
            return Vec::new();
        };
        if !play.can_seek(gone) {
            return vec![Effect::Redraw];
        }
        if play.pb.ident != grabbed {
            // 掴んでいる間に動画が変わった: 前の動画の位置を、次の動画へ送らない。
            self.set_note(&key, SEEK_CHANGED_NOTE, (super::OpKind::Tab, 0), now);
            return vec![Effect::Redraw];
        }
        self.seek_absolute(index, dest, now);
        vec![Effect::Redraw]
    }

    /// 絶対位置へのシーク(シークバー)。溜めていた相対の分は捨てる(あとから届くと、決めた位置からずれる)。
    pub(super) fn seek_absolute(&mut self, index: usize, seconds: f64, now: Instant) {
        let Some(key) = self.rows.get(index).map(|r| r.key.clone()) else {
            return;
        };
        let Some(target) = self.seek_target(&key) else {
            return;
        };
        if let Some(play) = self.rows[index].play.as_mut() {
            play.hold_at(seconds, now);
        }
        self.tabs.seeks.remove(&key);
        match target {
            SeekTarget::Tab(info) => self.tabs.out.push(TabCommand {
                key,
                tab: info,
                op: TabOp::Seek {
                    value: seconds.max(0.0),
                    relative: false,
                },
            }),
            SeekTarget::Media => self.push_media_seek(&key, seconds),
        }
    }

    fn seek_drag_row(&mut self) -> Option<&mut PlayRow> {
        let key = self.seek_dragging.clone()?;
        self.rows.iter_mut().find(|r| r.key == key)?.play.as_mut()
    }

    /// シークバーを掴んでいる行(窓の側が、動かしたときの位置を探すのに使う)。
    pub fn seek_dragging_index(&self) -> Option<usize> {
        let key = self.seek_dragging.as_ref()?;
        self.rows.iter().position(|r| &r.key == key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_fmt_time() {
        // Python 版 HelpersTest.test_fmt_time
        assert_eq!(fmt_time(0.0), "0:00");
        assert_eq!(fmt_time(65.9), "1:05");
        assert_eq!(fmt_time(3600.0 + 62.0), "1:01:02");
        assert_eq!(fmt_time(-3.0), "0:00");
    }

    // ---- Python 版 `tests/test_fixes.py` の TabTimeTest(段階2f。1d の時計の細かい場面)----
    // 時刻は Python 版と同じ数(行を作ったのが 100.0 秒)で書き、Instant に直す。知らせは「今のタブ」を少しずつ変えていく。

    use crate::bridge::Target;

    struct Clock {
        row: PlayRow,
        t0: Instant,
        info: TabInfo,
    }

    impl Clock {
        fn new() -> Self {
            let info = TabInfo {
                id: 7,
                window_id: 1,
                index: 0,
                title: "tab".to_owned(),
                favicon: String::new(),
                audible: true,
                muted: false,
                discarded: false,
                frozen: false,
                target: Some(Target {
                    frame_id: 0,
                    gen_id: "page".to_owned(),
                    eid: 1,
                    volume: 0.5,
                    muted: false,
                    paused: false,
                    current_time: 10.0,
                    duration: MediaLength::Seconds(60.0),
                    seekable: true,
                    advancing: None,
                }),
                kept: false,
                diag: None,
            };
            let t0 = Instant::now();
            let row = PlayRow::new(Playback::from_tab(&info).unwrap(), t0);
            Clock { row, t0, info }
        }

        fn at(&self, s: f64) -> Instant {
            self.t0 + Duration::from_secs_f64(s - 100.0)
        }

        /// 今のタブを `change` で変えて、`s` 秒に知らせが届いた。
        fn update(&mut self, s: f64, change: impl FnOnce(&mut Target)) {
            change(self.info.target.as_mut().unwrap());
            let at = self.at(s);
            self.row.update(Playback::from_tab(&self.info).unwrap(), at);
        }

        fn pos(&self, s: f64) -> f64 {
            self.row.position(self.at(s))
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    // test_fixes.TabTimeTest.test_repeated_sample_keeps_running_clock
    #[test]
    fn tab_time_repeated_sample_keeps_running_clock() {
        let mut c = Clock::new();
        c.update(100.8, |_| {});
        assert!(near(c.pos(101.0), 11.0));
    }

    // test_fixes.TabTimeTest.test_deferred_stops_clock_but_keeps_pause_mark
    #[test]
    fn tab_time_deferred_stops_clock_but_keeps_pause_mark() {
        let mut c = Clock::new();
        c.update(100.2, |t| t.advancing = Some(false));
        assert!(near(c.pos(110.0), 10.0));
        assert!(c.row.playing()); // 記号は ⏸ のまま(止まっているのは表示の時計だけ)
        c.update(110.0, |_| {});
        assert!(near(c.pos(120.0), 10.0));
    }

    // test_fixes.TabTimeTest.test_ready_change_resets_clock_even_with_same_raw_time
    #[test]
    fn tab_time_ready_change_resets_clock_even_with_same_raw_time() {
        let mut c = Clock::new();
        c.update(100.2, |t| t.advancing = Some(false));
        c.update(105.0, |t| t.advancing = Some(true));
        assert!(near(c.pos(105.5), 10.5));
        c.update(105.8, |_| {});
        assert!(near(c.pos(106.0), 11.0));
    }

    // test_fixes.TabTimeTest.test_buffer_wait_and_seeking_stop_after_running
    #[test]
    fn tab_time_buffer_wait_and_seeking_stop_after_running() {
        let mut c = Clock::new();
        c.update(100.2, |t| t.advancing = Some(true));
        assert!(near(c.pos(101.2), 11.0));
        c.update(102.0, |t| {
            t.advancing = Some(false);
            t.current_time = 11.8;
        });
        assert!(near(c.pos(110.0), 11.8));
        c.update(111.0, |t| t.advancing = Some(true));
        assert!(near(c.pos(112.0), 12.8));
    }

    // test_fixes.TabTimeTest.test_paused_overrides_advancing_and_legacy_keeps_old_clock
    #[test]
    fn tab_time_paused_overrides_advancing_and_legacy_keeps_old_clock() {
        let mut c = Clock::new();
        assert!(near(c.pos(101.0), 11.0));
        c.update(102.0, |t| {
            t.paused = true;
            t.advancing = Some(true);
        });
        assert!(near(c.pos(110.0), 10.0));
        assert!(!c.row.playing()); // ▶
    }

    // test_fixes.TabTimeTest.test_new_sample_moves_baseline_forward
    #[test]
    fn tab_time_new_sample_moves_baseline_forward() {
        let mut c = Clock::new();
        c.update(100.8, |t| t.current_time = 11.3);
        assert!(near(c.pos(101.0), 11.5));
    }

    // test_fixes.TabTimeTest.test_seek_backward_uses_new_raw_time
    #[test]
    fn tab_time_seek_backward_uses_new_raw_time() {
        let mut c = Clock::new();
        c.update(100.8, |t| t.current_time = 4.0);
        assert!(near(c.pos(101.0), 4.2));
    }

    // test_fixes.TabTimeTest.test_pause_and_resume_with_same_raw_time
    #[test]
    fn tab_time_pause_and_resume_with_same_raw_time() {
        let mut c = Clock::new();
        c.update(100.8, |t| t.paused = true);
        assert!(near(c.pos(101.8), 10.0));
        c.update(102.0, |t| t.paused = false);
        assert!(near(c.pos(102.5), 10.5));
    }

    // test_fixes.TabTimeTest.test_target_change_with_same_raw_time_resets_baseline
    #[test]
    fn tab_time_target_change_with_same_raw_time_resets_baseline() {
        let changes: [fn(&mut Target); 3] = [
            |t| t.frame_id = 1,
            |t| t.gen_id = "other".to_owned(),
            |t| t.eid = 2,
        ];
        for change in changes {
            let mut c = Clock::new();
            c.update(100.8, change);
            assert!(near(c.pos(101.0), 10.2));
        }
    }

    // test_fixes.TabTimeTest.test_local_seek_rechecks_raw_after_hold_expires
    #[test]
    fn tab_time_local_seek_rechecks_raw_after_hold_expires() {
        let mut c = Clock::new();
        let at = c.at(100.2);
        c.row.hold_at(30.0, at);
        c.update(100.5, |_| {});
        assert!(near(c.pos(100.5), 30.3));
        c.update(101.1, |_| {});
        assert!(near(c.pos(101.1), 10.0));
    }
}
