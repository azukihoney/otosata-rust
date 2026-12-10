//! Python 版 `tests/test_pane.py`(`PaneTest` → `pane_`)と `tests/test_pin.py`(`PinTest` → `pin_`)のうち、
//! 段階1a に割り振った分。全体の音量の行・出力先の一覧・「鳴っていない」の組(段階2・1e)は、1a には無いので
//! 並びの期待値からは除いてある。

use std::collections::HashSet;

use super::*;
use crate::audio_demo::DemoBackend;
use crate::audio_worker::Backend;

/// 偽の音声の窓口。命令はその場で効かせ(Python 版の同期の FakeBackend と同じ)、結果を覚えておく。
struct FakePort {
    all: Vec<AppInfo>,
    gone: HashSet<String>,
    visible: Vec<AppInfo>,
    last_id: u64,
    results: Vec<(u64, CommandStatus)>,
    polls: usize,
    ready: bool,
    error: String,
    output: bool,
    /// 行ごとのピーク(Python 版の FakeBackend.levels)。
    levels: std::collections::HashMap<String, f32>,
    peak_polls: usize,
    /// 出力機器(段階2a。Python 版の FakeBackend.devs)。1a〜1e のテストは空のまま(全体の行を出さない)。
    devs: Vec<crate::audio::Device>,
    master_volume: f32,
    master_muted: bool,
    master_level: f32,
    /// false なら切り替えに失敗する(非公開の仕組みが壊れた想定)。
    switch_ok: bool,
    /// devs と音量から作った、いまの全体の音量(sync で作り直す)。
    master: Option<crate::audio::Master>,
    /// 戻す途中の知らせ(段階2d)。
    restore: String,
}

impl FakePort {
    fn demo() -> Self {
        let apps = DemoBackend::new().capture().unwrap().apps;
        let mut port = FakePort {
            all: apps,
            gone: HashSet::new(),
            visible: Vec::new(),
            last_id: 0,
            results: Vec::new(),
            polls: 0,
            ready: true,
            error: String::new(),
            output: true,
            levels: std::collections::HashMap::new(),
            peak_polls: 0,
            devs: Vec::new(),
            master_volume: 0.6,
            master_muted: false,
            master_level: 0.0,
            switch_ok: true,
            master: None,
            restore: String::new(),
        };
        port.sync();
        port
    }

    /// 出力機器が2つある形(Python 版の FakeBackend の既定。test_2_master_solo が使う)。
    fn with_devices() -> Self {
        let dev = |id: &str, name: &str, is_default| crate::audio::Device {
            id: id.to_owned(),
            name: name.to_owned(),
            is_default,
        };
        let mut port = FakePort::demo();
        port.devs = vec![
            dev("dev-a", "ヘッドホン (デモ)", true),
            dev("dev-b", "スピーカー (デモ)", false),
        ];
        port.sync();
        port
    }

    fn sync(&mut self) {
        self.visible = self
            .all
            .iter()
            .filter(|a| !self.gone.contains(&a.key))
            .cloned()
            .collect();
        self.master = self
            .devs
            .iter()
            .find(|d| d.is_default)
            .map(|d| crate::audio::Master {
                device_id: d.id.clone(),
                device_name: d.name.clone(),
                volume: self.master_volume,
                muted: self.master_muted,
            });
    }

    fn app(&mut self, key: &str) -> &mut AppInfo {
        self.all.iter_mut().find(|a| a.key == key).unwrap()
    }

    fn vol(&self, key: &str) -> i32 {
        percent(self.all.iter().find(|a| a.key == key).unwrap().volume)
    }

    fn muted(&self, key: &str) -> bool {
        self.all.iter().find(|a| a.key == key).unwrap().muted
    }

    fn set_gone(&mut self, key: &str, gone: bool) {
        if gone {
            self.gone.insert(key.to_owned());
        } else {
            self.gone.remove(key);
        }
        self.sync();
    }
}

impl AudioPort for FakePort {
    fn apps(&self) -> &[AppInfo] {
        &self.visible
    }

    fn request(&mut self, op: Op, key: &str) -> u64 {
        self.last_id += 1;
        if key == crate::audio::MASTER_KEY {
            let ok = match op {
                Op::Volume(v) => {
                    self.master_volume = crate::audio::clamp01(v);
                    true
                }
                Op::Mute(m) => {
                    self.master_muted = m;
                    true
                }
                Op::Device(id) if self.switch_ok && self.devs.iter().any(|d| d.id == id) => {
                    for d in &mut self.devs {
                        d.is_default = d.id == id;
                    }
                    true
                }
                _ => false,
            };
            self.sync();
            let status = if ok {
                CommandStatus::Done
            } else {
                CommandStatus::Failed
            };
            self.results.push((self.last_id, status));
            return self.last_id;
        }
        let ok = !self.gone.contains(key) && self.all.iter().any(|a| a.key == key);
        if ok {
            let app = self.app(key);
            match op {
                Op::Volume(v) => app.volume = crate::audio::clamp01(v),
                Op::Mute(m) => app.muted = m,
                _ => {}
            }
            self.sync();
        }
        let status = if ok {
            CommandStatus::Done
        } else {
            CommandStatus::Failed
        };
        self.results.push((self.last_id, status));
        self.last_id
    }

    fn poll_state(&mut self) {
        self.polls += 1;
    }

    fn ready(&self) -> bool {
        self.ready
    }

    fn error(&self) -> &str {
        &self.error
    }

    fn has_output(&self) -> bool {
        self.output
    }

    fn poll_peaks(&mut self) {
        self.peak_polls += 1;
    }

    fn peak(&self, key: &str) -> f32 {
        self.levels.get(key).copied().unwrap_or(0.0)
    }

    fn master(&self) -> Option<&crate::audio::Master> {
        self.master.as_ref()
    }

    fn master_peak(&self) -> f32 {
        if self.master_muted {
            0.0
        } else {
            self.master_level
        }
    }

    fn devices(&self) -> &[crate::audio::Device] {
        &self.devs
    }

    fn restore_note(&self) -> &str {
        &self.restore
    }
}

const MS: Duration = Duration::from_millis(1);

struct T {
    pane: Pane,
    port: FakePort,
    now: Instant,
}

impl T {
    /// ペインを開いて、滑り込みが終わるまで進める(Python 版の setUp の qWait(250))。
    fn open(mode: Mode) -> Self {
        Self::open_with(mode, FakePort::demo())
    }

    fn open_with(mode: Mode, port: FakePort) -> Self {
        let mut t = T {
            pane: Pane::new(),
            port,
            now: Instant::now(),
        };
        t.pane.open(mode, &mut t.port, t.now);
        t.wait(250);
        t
    }

    fn wait(&mut self, ms: u64) -> Vec<Effect> {
        self.wait_cursor(ms, true)
    }

    /// 時間を進める。`inside` はそのときカーソルが窓の中にあるか。
    fn wait_cursor(&mut self, ms: u64, inside: bool) -> Vec<Effect> {
        self.now += MS * ms as u32;
        self.pane.tick(self.now, inside, &mut self.port)
    }

    fn key(&mut self, k: Key) {
        self.pane.key(k, false, &mut self.port, self.now);
    }

    fn refresh(&mut self) {
        let apps = self.port.visible.clone();
        self.pane.apply_apps(&apps);
    }

    /// 届いた命令の結果をペインへ渡す(本番では pump() の Command)。
    fn deliver(&mut self) {
        for (id, status) in std::mem::take(&mut self.port.results) {
            self.pane
                .command_result(id, status, "", &mut self.port, self.now);
        }
    }

    fn sel_key(&self) -> &str {
        &self.pane.rows[self.pane.sel].key
    }

    fn index(&self, key: &str) -> usize {
        self.pane.rows.iter().position(|r| r.key == key).unwrap()
    }

    fn row(&self, key: &str) -> &PaneRow {
        &self.pane.rows[self.index(key)]
    }
}

// ---- PaneTest ----

#[test]
fn pane_order_on_open() {
    let t = T::open(Mode::Key);
    // 鳴っているもの → 鳴っていないもの(名前順。日本語名は英字の後ろ) → システム音
    assert_eq!(
        t.pane.order(),
        [
            "helium",
            "spotify",
            "group:silent",
            "zoom",
            "game",
            "system"
        ]
    );
    assert_eq!(t.sel_key(), "helium"); // 最初に選ぶのは一番上のアプリ
    assert!(t.pane.is_open() && !t.pane.is_animating());
}

#[test]
fn pane_arrow_keys_change_selected_volume_only() {
    let mut t = T::open(Mode::Key);
    let before_spotify = t.port.vol("spotify");
    t.key(Key::Left);
    assert_eq!(t.port.vol("helium"), 80 - KEY_STEP);
    assert_eq!(t.port.vol("spotify"), before_spotify);
    t.key(Key::Down);
    t.key(Key::Right);
    assert_eq!(t.port.vol("spotify"), before_spotify + KEY_STEP);
}

#[test]
fn pane_shift_arrow_is_reserved() {
    let mut t = T::open(Mode::Key);
    t.pane.key(Key::Right, true, &mut t.port, t.now);
    assert_eq!(t.port.vol("helium"), 80);
}

#[test]
fn pane_volume_clamps() {
    let mut t = T::open(Mode::Key);
    for _ in 0..30 {
        t.key(Key::Right);
    }
    assert_eq!(t.port.vol("helium"), 100);
    for _ in 0..30 {
        t.key(Key::Left);
    }
    assert_eq!(t.port.vol("helium"), 0);
}

#[test]
fn pane_selection_clamps() {
    let mut t = T::open(Mode::Key);
    for _ in 0..10 {
        t.key(Key::Up);
    }
    assert_eq!(t.pane.sel, 0);
    for _ in 0..10 {
        t.key(Key::Down);
    }
    assert_eq!(t.pane.sel, t.pane.rows.len() - 1);
}

#[test]
fn pane_mute_key_toggles() {
    let mut t = T::open(Mode::Key);
    t.key(Key::M);
    assert!(t.port.muted("helium"));
    assert!(!t.row("helium").muted); // 結果が届くまで成功の表示にしない(1a-4)
    t.deliver();
    assert!(t.row("helium").muted);
    t.key(Key::M);
    assert!(!t.port.muted("helium"));
}

#[test]
fn pane_mute_button() {
    let mut t = T::open(Mode::Key);
    let zoom = t.index("zoom");
    t.pane.click_mute(zoom, &mut t.port, t.now);
    assert!(!t.port.muted("zoom"));
}

#[test]
fn pane_no_reorder_while_open_and_new_app_goes_above_group() {
    let mut t = T::open(Mode::Key);
    t.port.app("game").active = true; // 並びの条件が変わっても
    let mut new = t.port.app("spotify").clone();
    new.key = "new".to_owned();
    new.name = "AAA New".to_owned();
    t.port.all.push(new);
    t.port.sync();
    t.refresh();
    // 新しく出てきたアプリは鳴り始めたもの → 鳴っている組の最後。ほかは動かさない
    assert_eq!(
        t.pane.order(),
        [
            "helium",
            "spotify",
            "new",
            "group:silent",
            "zoom",
            "game",
            "system"
        ]
    );
    assert!(!t.pane.is_hidden(t.index("new")));
    assert!(t.pane.is_hidden(t.index("game"))); // 畳んだ組の中(1e-1。Python 版と同じ)
}

#[test]
fn pane_gone_row_stays_and_rejects() {
    let mut t = T::open(Mode::Key);
    t.port.set_gone("spotify", true);
    t.refresh();
    assert!(t.row("spotify").gone);
    assert!(t.pane.order().contains(&"spotify")); // 行は残る
    t.key(Key::Down);
    t.key(Key::M); // 消えた行には何もしない
    t.key(Key::Left);
    assert!(!t.port.muted("spotify"));
    assert_eq!(t.port.vol("spotify"), 55);
    assert!(t.port.results.is_empty()); // 命令も送っていない
}

#[test]
fn pane_gone_row_comes_back() {
    let mut t = T::open(Mode::Key);
    t.port.set_gone("spotify", true);
    t.refresh();
    t.port.set_gone("spotify", false);
    t.refresh();
    assert!(!t.row("spotify").gone);
}

#[test]
fn pane_backend_refusal_marks_gone() {
    let mut t = T::open(Mode::Key);
    t.port.set_gone("helium", true); // 次の取り直しより先に操作した
    t.key(Key::Left);
    t.deliver(); // 失敗が届くと、本当の値で表示し直す → 行が無いので gone
    assert!(t.row("helium").gone);
}

#[test]
fn pane_external_change_is_reflected() {
    let mut t = T::open(Mode::Key);
    t.port.app("helium").volume = 0.25;
    t.port.sync();
    t.refresh();
    assert_eq!(t.row("helium").volume, 25);
}

#[test]
fn pane_escape_closes_with_slide() {
    let mut t = T::open(Mode::Key);
    t.key(Key::Escape);
    assert!(t.pane.is_closing());
    let effects = t.wait(250);
    assert!(effects.contains(&Effect::Hide));
    assert!(!t.pane.is_visible());
    assert!(!t.pane.is_closing());
}

#[test]
fn pane_reopen_resorts() {
    let mut t = T::open(Mode::Key);
    t.key(Key::Escape);
    t.wait(250);
    t.port.app("helium").active = false;
    t.port.sync();
    t.pane.open(Mode::Key, &mut t.port, t.now);
    t.wait(250);
    // 開き直したときだけ並べ直す。鳴っていない組は名前順(日本語名は英字の後ろ)
    assert_eq!(
        t.pane.order(),
        [
            "spotify",
            "group:silent",
            "helium",
            "zoom",
            "game",
            "system"
        ]
    );
    assert_eq!(t.sel_key(), "spotify");
}

#[test]
fn pane_leave_does_not_close_before_enter() {
    // 開いてから一度も入っていなければ、出ても閉じない
    let mut t = T::open(Mode::Key);
    t.pane.mouse_leave(t.now);
    t.wait_cursor(500, false);
    assert!(t.pane.is_open());
}

#[test]
fn pane_leave_after_enter_starts_timer() {
    let mut t = T::open(Mode::Key);
    t.pane.mouse_enter();
    t.pane.mouse_leave(t.now);
    t.pane.mouse_enter(); // 戻ってきたら取り消す
    t.wait_cursor(500, false);
    assert!(t.pane.is_open());
    t.pane.mouse_leave(t.now);
    t.wait_cursor(300, false);
    assert!(t.pane.is_open()); // 0.4 秒たつまでは閉じない
    t.wait_cursor(150, false);
    assert!(t.pane.is_closing());
}

// ---- PinTest ----

#[test]
fn pin_button_toggles() {
    // 一覧より下にあることは pane_view のテスト(pin_button_is_below_the_list)で確かめる。
    let mut t = T::open(Mode::Key);
    assert!(!t.pane.pinned);
    t.pane.set_pinned(!t.pane.pinned);
    assert!(t.pane.pinned);
    t.pane.set_pinned(!t.pane.pinned);
    assert!(!t.pane.pinned);
}

#[test]
fn pin_p_key_toggles() {
    let mut t = T::open(Mode::Key);
    t.key(Key::P);
    assert!(t.pane.pinned);
    t.key(Key::P);
    assert!(!t.pane.pinned);
}

#[test]
fn pin_pinned_ignores_cursor_leave() {
    let mut t = T::open(Mode::Mouse);
    t.pane.set_pinned(true);
    t.pane.mouse_enter();
    t.pane.mouse_leave(t.now);
    t.wait_cursor(500, false);
    assert!(!t.pane.is_closing());
}

#[test]
fn pin_unpinned_closes_on_cursor_leave() {
    let mut t = T::open(Mode::Mouse);
    t.pane.mouse_enter();
    t.pane.mouse_leave(t.now);
    t.wait_cursor(500, false);
    assert!(t.pane.is_closing());
}

#[test]
fn pin_pinned_ignores_grace() {
    let mut t = T::open(Mode::Mouse);
    t.pane.set_pinned(true);
    t.wait_cursor(3000, false);
    assert!(!t.pane.is_closing());
    // 固定していなければ、同じ状態で閉じる(前提の確かめ)
    let mut t = T::open(Mode::Mouse);
    t.wait_cursor(3000, false);
    assert!(t.pane.is_closing());
}

#[test]
fn pin_pinning_stops_pending_close_timers() {
    let mut t = T::open(Mode::Mouse);
    t.pane.mouse_enter();
    t.pane.mouse_leave(t.now); // 0.4 秒後に閉じる予定
    t.pane.set_pinned(true);
    t.wait_cursor(3000, false);
    assert!(t.pane.is_open());
}

#[test]
fn pin_pinned_ignores_focus_loss() {
    let mut t = T::open(Mode::Key);
    t.pane.set_pinned(true);
    t.pane.activation(true, t.now);
    t.pane.activation(false, t.now);
    assert!(!t.pane.is_closing());
}

#[test]
fn pin_unpinned_closes_on_focus_loss() {
    let mut t = T::open(Mode::Key);
    t.pane.activation(true, t.now);
    t.pane.activation(false, t.now);
    assert!(t.pane.is_closing());
}

#[test]
fn pin_escape_closes_and_unpins() {
    let mut t = T::open(Mode::Key);
    t.pane.set_pinned(true);
    t.key(Key::Escape);
    assert!(t.pane.is_closing());
    assert!(!t.pane.pinned);
    t.wait(250);
    t.pane.open(Mode::Key, &mut t.port, t.now);
    assert!(!t.pane.pinned);
}

#[test]
fn pin_hotkey_closes_even_when_pinned() {
    let mut t = T::open(Mode::Key);
    t.pane.set_pinned(true);
    t.pane.toggle_hotkey(&mut t.port, t.now);
    assert!(t.pane.is_closing());
}

// ---- 1a で新しく書いた判断 ----

#[test]
fn dragging_keeps_pane_open_after_cursor_leaves() {
    // SPEC §3: どの状態でも、スライダーを掴んでいる間は閉じない。
    let mut t = T::open(Mode::Mouse);
    t.pane.mouse_enter();
    let helium = t.index("helium");
    t.pane.drag_start(helium, 40, &mut t.port, t.now);
    assert_eq!(t.port.vol("helium"), 40);
    t.pane.mouse_leave(t.now);
    t.wait_cursor(500, false);
    assert!(t.pane.is_open());
    t.pane.drag_move(20, &mut t.port, t.now);
    assert_eq!(t.port.vol("helium"), 20);
    t.pane.drag_end();
    t.wait_cursor(500, false);
    assert!(t.pane.is_closing()); // 離して、まだ外にいれば閉じる
}

#[test]
fn dragging_keeps_pane_open_on_focus_loss() {
    let mut t = T::open(Mode::Key);
    t.pane.activation(true, t.now);
    let helium = t.index("helium");
    t.pane.drag_start(helium, 40, &mut t.port, t.now);
    t.pane.activation(false, t.now);
    assert!(t.pane.is_open());
}

#[test]
fn pending_volume_is_not_overwritten_by_stale_refresh() {
    let mut t = T::open(Mode::Key);
    t.key(Key::Left); // 75 を頼んだ(結果はまだ届いていない)
    t.port.app("helium").volume = 0.80; // 頼む前に取った古い値が届いた
    t.port.sync();
    t.refresh();
    assert_eq!(t.row("helium").volume, 75);
    t.deliver(); // 結果が届いたら、本当の値で表示し直す
    assert_eq!(t.row("helium").volume, 80);
}

#[test]
fn old_result_does_not_release_newer_pending_value() {
    let mut t = T::open(Mode::Key);
    t.key(Key::Left); // id 1: 75
    let first = t.port.results.remove(0);
    t.key(Key::Left); // id 2: 70
    t.port.app("helium").volume = 0.75; // 1つ目までしか効いていない値が届いた
    t.port.sync();
    t.pane
        .command_result(first.0, first.1, "", &mut t.port, t.now);
    assert_eq!(t.row("helium").volume, 70); // 新しいほうの待ちは外さない
}

#[test]
fn mouse_toggle_then_hotkey_promotes_then_closes() {
    let mut t = T::open(Mode::Mouse);
    let effects = t.pane.toggle_hotkey(&mut t.port, t.now);
    assert!(effects.contains(&Effect::Activate));
    assert_eq!(t.pane.mode, Mode::Key);
    assert!(t.pane.is_open());
    t.pane.toggle_hotkey(&mut t.port, t.now);
    assert!(t.pane.is_closing());
    t.wait(250);
    let effects = t.pane.toggle_mouse(&mut t.port, t.now);
    assert_eq!(effects, [Effect::Show(Mode::Mouse), Effect::Redraw]); // マウスの形では前面にしない
}

#[test]
fn open_polls_and_refreshes_every_second() {
    let mut t = T::open(Mode::Key);
    assert_eq!(t.port.polls, 1); // 開いた直後に取り直す
    t.wait(800);
    assert_eq!(t.port.polls, 2); // 開いてから 1 秒
    t.wait(1000);
    assert_eq!(t.port.polls, 3);
    t.key(Key::Escape);
    t.wait(3000);
    assert_eq!(t.port.polls, 3); // 閉じたら取り直さない
}

#[test]
fn selection_scrolls_into_view() {
    let mut t = T::open(Mode::Key);
    t.pane.set_viewport(crate::pane_view::ROW_H * 2); // 2行ぶんしか見えない
    t.key(Key::Down);
    t.key(Key::Down); // 3行目(組の見出し)
    let sel_bottom =
        t.pane.row_top(t.pane.sel) + crate::pane_view::row_height(&t.pane.rows[t.pane.sel]);
    assert_eq!(t.pane.scroll, sel_bottom - 2 * crate::pane_view::ROW_H);
    t.key(Key::Up);
    t.key(Key::Up);
    assert_eq!(t.pane.scroll, 0);
}

#[test]
fn new_app_above_selection_keeps_selected_row() {
    let mut t = T::open(Mode::Key);
    t.pane.toggle_group(); // 組を開いて
    t.key(Key::Down);
    t.key(Key::Down);
    t.key(Key::Down); // zoom
    let mut new = t.port.app("spotify").clone();
    new.key = "new".to_owned();
    t.port.all.push(new);
    t.port.sync();
    t.refresh();
    assert_eq!(t.sel_key(), "zoom");
}

#[test]
fn first_apps_after_opening_empty_are_sorted_like_open() {
    // 音声の準備ができる前に開いた(行が0件)あと、最初に届いた値は開いたときと同じ並べ方にする。
    let mut port = FakePort::demo();
    let apps = port.visible.clone();
    port.visible.clear();
    let mut pane = Pane::new();
    pane.open(Mode::Key, &mut port, Instant::now());
    assert!(pane.rows.is_empty());
    pane.apply_apps(&apps);
    assert_eq!(
        pane.order(),
        [
            "helium",
            "spotify",
            "group:silent",
            "zoom",
            "game",
            "system"
        ]
    );
    assert_eq!(pane.sel, 0);
}

// ---- 1a-4: 結果を待つ間の知らせ(時間はテストが進める)----

fn note(t: &T, key: &str) -> Option<String> {
    t.row(key).note.as_ref().map(|n| n.text.clone())
}

#[test]
fn waiting_note_only_after_delay_and_cleared_by_result() {
    let mut t = T::open(Mode::Key);
    t.key(Key::M); // 結果は deliver() まで届かない
    t.wait(150);
    assert_eq!(note(&t, "helium"), None);
    t.wait(60);
    assert_eq!(note(&t, "helium").as_deref(), Some(WAITING_NOTE));
    t.deliver();
    assert_eq!(note(&t, "helium"), None);
    assert!(t.row("helium").muted);
}

#[test]
fn old_request_timer_does_not_show_note_for_newer_request() {
    let mut t = T::open(Mode::Key);
    t.key(Key::M);
    t.wait(100);
    t.key(Key::M); // 新しい要求。古いほうの 200ms では出さない
    t.wait(120);
    assert_eq!(note(&t, "helium"), None);
    t.wait(100);
    assert_eq!(note(&t, "helium").as_deref(), Some(WAITING_NOTE));
}

#[test]
fn failure_note_shows_at_once_and_expires() {
    let mut t = T::open(Mode::Key);
    t.port.set_gone("helium", true); // 書けない
    t.key(Key::M);
    t.deliver();
    assert_eq!(note(&t, "helium").as_deref(), Some(ERR_UNKNOWN));
    t.wait(NOTE_SHOW.as_millis() as u64 - 10);
    assert!(note(&t, "helium").is_some());
    t.wait(20);
    assert_eq!(note(&t, "helium"), None);
}

#[test]
fn late_result_shows_error_for_latest_request_only() {
    let mut t = T::open(Mode::Key);
    t.key(Key::M);
    let first = t.port.results.remove(0).0;
    t.key(Key::M);
    let late = "音声処理の応答が遅れています。結果を確認中です";
    t.pane
        .command_result(first, CommandStatus::Pending, late, &mut t.port, t.now);
    assert_eq!(note(&t, "helium"), None); // 古い要求の期限超過は出さない
    let second = t.port.results[0].0;
    t.pane
        .command_result(second, CommandStatus::Pending, late, &mut t.port, t.now);
    assert_eq!(note(&t, "helium").as_deref(), Some(late));
    assert!(t.pane.has_waiting()); // 取り消しではない。遅れて届く結果を待つ
}

#[test]
fn done_does_not_clear_note_of_other_operation() {
    let mut t = T::open(Mode::Key);
    t.key(Key::Left); // 音量
    let volume = t.port.results.remove(0).0;
    t.pane
        .command_result(volume, CommandStatus::Failed, "失敗", &mut t.port, t.now);
    t.key(Key::M); // ミュートは成功
    t.deliver();
    assert_eq!(note(&t, "helium").as_deref(), Some("失敗"));
}

#[test]
fn status_text_tells_loading_failure_and_no_output_apart() {
    assert_eq!(status_text(false, "", false), LOADING_NOTE);
    assert_eq!(status_text(true, "", false), NO_OUTPUT_NOTE);
    assert_eq!(status_text(true, "読めない", true), "読めない");
    assert_eq!(status_text(false, "読めない", false), "読めない");
    assert_eq!(status_text(true, "", true), "");
}

#[test]
fn status_line_shrinks_the_list_and_follows_audio_changes() {
    let mut port = FakePort::demo();
    port.ready = false;
    port.visible.clear();
    let mut pane = Pane::new();
    pane.set_viewport(400);
    pane.open(Mode::Key, &mut port, Instant::now());
    assert_eq!(pane.status, LOADING_NOTE);
    assert_eq!(
        pane.viewport(),
        400 - crate::pane_view::STATUS_H - crate::pane_view::GAP
    );
    // 準備ができる前の Changed では、行を作り直さない(空の一覧を「対象なし」にしない)
    pane.audio_changed(&mut port);
    assert!(pane.rows.is_empty());
    port.ready = true;
    port.sync();
    let effects = pane.audio_changed(&mut port);
    assert_eq!(pane.status, "");
    assert_eq!(pane.viewport(), 400);
    assert!(effects.contains(&Effect::Redraw));
    assert_eq!(pane.rows.len(), 6); // 5つのアプリと組の見出し
}

#[test]
fn note_makes_row_taller_for_scrolling() {
    let mut t = T::open(Mode::Key);
    let step = crate::pane_view::ROW_H + crate::pane_view::ROW_GAP;
    assert_eq!(t.pane.row_top(2), 2 * step);
    t.key(Key::M);
    t.wait(250); // 1行目に「変更を確認中です」
    assert_eq!(t.pane.row_top(2), 2 * step + crate::pane_view::NOTE_H);
}

#[test]
fn mute_shows_real_value_from_refresh_while_waiting() {
    // 結果を待っている間も、取り直した本当の値を出す(音量と違って、入れた値を保たない)。
    let mut t = T::open(Mode::Key);
    t.key(Key::M); // 偽の窓口では、頼んだ時点で効いている
    assert!(!t.row("helium").muted);
    t.refresh(); // 結果より先に、効いたあとの値が届いた
    assert!(t.row("helium").muted);
    assert!(t.pane.has_waiting());
}

// ---- Python 版 tests/test_1b.py(段階1b)----
// `ShouldOpenTest` は段階0.5 で `src/wheel.rs` へ移し済み。ここは MouseModeTest・KeyModeTest・
// RowWheelTest・MeterTest。

// MouseModeTest(Python 版は窓の属性とタイマーを見ていた。Rust 版は返す Effect と、時間を進めた結果で見る)

#[test]
fn mouse_mode_test_mode_and_no_activation_attr() {
    let mut port = FakePort::demo();
    let mut pane = Pane::new();
    let effects = pane.open(Mode::Mouse, &mut port, Instant::now());
    assert_eq!(pane.mode, Mode::Mouse);
    assert!(effects.contains(&Effect::Show(Mode::Mouse)));
    assert!(!effects.contains(&Effect::Activate)); // フォーカスを奪わない
}

#[test]
fn mouse_mode_test_grace_closes_if_never_entered() {
    let mut t = T::open(Mode::Mouse);
    t.wait_cursor(ENTER_GRACE.as_millis() as u64, false);
    assert!(t.pane.is_closing());
}

#[test]
fn mouse_mode_test_enter_cancels_grace() {
    let mut t = T::open(Mode::Mouse);
    t.pane.mouse_enter();
    t.wait_cursor(3000, false); // 入ったあと出ていない(出たら 0.4 秒で閉じる別の決まり)
    assert!(t.pane.is_open());
}

#[test]
fn mouse_mode_test_activation_change_does_not_close_in_mouse_mode() {
    let mut t = T::open(Mode::Mouse);
    t.pane.mouse_enter();
    t.pane.activation(true, t.now);
    t.pane.activation(false, t.now);
    assert!(t.pane.is_open());
}

#[test]
fn mouse_mode_test_hotkey_promotes_instead_of_closing() {
    let mut t = T::open(Mode::Mouse);
    let effects = t.pane.toggle_hotkey(&mut t.port, t.now);
    assert!(t.pane.is_open());
    assert_eq!(t.pane.mode, Mode::Key);
    assert!(effects.contains(&Effect::Activate));
    t.wait_cursor(3000, false); // 猶予は止まっている
    assert!(t.pane.is_open());
    t.pane.toggle_hotkey(&mut t.port, t.now); // もう一度押すと閉じる
    assert!(t.pane.is_closing());
}

#[test]
fn mouse_mode_test_close_stops_timers() {
    let mut t = T::open(Mode::Mouse);
    t.pane.close(t.now);
    t.wait(250);
    assert!(!t.pane.is_visible());
    assert_eq!(t.pane.next_deadline(t.now), None); // 猶予・取り直し・メーターのどれも残っていない
    let (polls, peaks) = (t.port.polls, t.port.peak_polls);
    t.wait(3000);
    assert_eq!((t.port.polls, t.port.peak_polls), (polls, peaks));
}

#[test]
fn mouse_mode_test_key_mode_reopen_clears_mouse_attr() {
    let mut t = T::open(Mode::Mouse);
    t.pane.close(t.now);
    t.wait(250);
    let effects = t.pane.open(Mode::Key, &mut t.port, t.now);
    assert!(effects.contains(&Effect::Activate));
    t.wait_cursor(3000, false); // 猶予で閉じない
    assert!(t.pane.is_open());
}

// KeyModeTest

#[test]
fn key_mode_test_key_mode_has_no_grace() {
    let mut t = T::open(Mode::Key);
    let peaks = t.port.peak_polls;
    t.wait_cursor(3000, false);
    assert!(t.pane.is_open());
    assert!(t.port.peak_polls > peaks); // メーターは回っている
}

// RowWheelTest

fn wheel(t: &mut T, key: &str, delta: i32) {
    let i = t.index(key);
    t.pane.wheel_row(i, delta, &mut t.port, t.now);
}

#[test]
fn row_wheel_test_one_notch_up_and_down() {
    let mut t = T::open(Mode::Key);
    wheel(&mut t, "spotify", 120);
    assert_eq!(t.port.vol("spotify"), 57); // 1目盛りで 2%(Python 版の WHEEL_STEP)
    wheel(&mut t, "spotify", -240);
    assert_eq!(t.port.vol("spotify"), 53);
}

#[test]
fn row_wheel_test_small_deltas_accumulate() {
    let mut t = T::open(Mode::Key);
    for _ in 0..3 {
        wheel(&mut t, "spotify", 40);
    }
    assert_eq!(t.port.vol("spotify"), 55 + WHEEL_STEP);
    wheel(&mut t, "spotify", 40);
    assert_eq!(t.port.vol("spotify"), 55 + WHEEL_STEP); // まだ 1目盛りに満たない
}

#[test]
fn row_wheel_test_wheel_does_not_touch_other_rows() {
    let mut t = T::open(Mode::Key);
    wheel(&mut t, "spotify", 120);
    assert_eq!(t.port.vol("helium"), 80);
}

#[test]
fn row_wheel_test_wheel_clamps() {
    let mut t = T::open(Mode::Key);
    wheel(&mut t, "zoom", 120 * 5); // 100%
    assert_eq!(t.port.vol("zoom"), 100);
}

#[test]
fn row_wheel_test_gone_row_ignores_wheel() {
    let mut t = T::open(Mode::Key);
    t.port.set_gone("spotify", true);
    t.refresh();
    wheel(&mut t, "spotify", 120);
    t.port.set_gone("spotify", false);
    assert_eq!(t.port.vol("spotify"), 55);
}

// MeterTest

fn set_levels(t: &mut T, levels: &[(&str, f32)]) {
    t.port.levels = levels.iter().map(|(k, v)| (k.to_string(), *v)).collect();
}

#[test]
fn meter_test_levels_light_bars() {
    let mut t = T::open(Mode::Key);
    set_levels(&mut t, &[("helium", 0.6), ("spotify", 0.13), ("zoom", 0.0)]);
    t.pane.update_meters(&mut t.port);
    assert_eq!(lit(t.row("helium").level), 4);
    assert_eq!(lit(t.row("spotify").level), 2);
    assert_eq!(lit(t.row("zoom").level), 0);
    assert_eq!(lit(t.row("game").level), 0); // 値が無い行は 0
}

#[test]
fn meter_test_meter_falls_slowly() {
    let mut t = T::open(Mode::Key);
    set_levels(&mut t, &[("helium", 0.6)]);
    t.pane.update_meters(&mut t.port);
    set_levels(&mut t, &[("helium", 0.0)]);
    t.pane.update_meters(&mut t.port);
    assert!((t.row("helium").level - (0.6 - METER_FALL)).abs() < 1e-6);
    for _ in 0..20 {
        t.pane.update_meters(&mut t.port);
    }
    assert_eq!(t.row("helium").level, 0.0);
}

#[test]
fn meter_test_gone_row_meter_is_zero() {
    let mut t = T::open(Mode::Key);
    set_levels(&mut t, &[("spotify", 0.9)]);
    t.pane.update_meters(&mut t.port);
    t.port.set_gone("spotify", true);
    t.refresh();
    for _ in 0..20 {
        t.pane.update_meters(&mut t.port);
    }
    assert_eq!(lit(t.row("spotify").level), 0);
}

#[test]
fn meter_moves_on_its_own_timer_while_open() {
    // 1b で新しく書いた決まり: 開いている間は 50ms ごとにピークを頼み、棒の数が変わったら描き直す。
    let mut t = T::open(Mode::Key);
    set_levels(&mut t, &[("helium", 0.6)]);
    let effects = t.wait(METER_INTERVAL.as_millis() as u64);
    assert_eq!(lit(t.row("helium").level), 4);
    assert!(effects.contains(&Effect::Redraw));
    let effects = t.wait(METER_INTERVAL.as_millis() as u64); // 変わらなければ描き直さない
    assert!(!effects.contains(&Effect::Redraw));
}

// ---- 段階2a: 全体の音量の行と出力先の一覧(test_2_master_solo の MasterTest)----
mod master;
