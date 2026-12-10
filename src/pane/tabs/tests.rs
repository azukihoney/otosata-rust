//! Python 版 `tests/test_1c_pane.py`(`TabsPaneTest` → `tabs_pane_`、`SyntheticBrowserTest` → `synthetic_browser_`)
//! と、`tests/test_pin.py` の `test_pinned_stays_after_tab_activate_and_front`(タブの分)。
//!
//! Python 版の FakeTabs(命令を覚えるだけの窓口)の代わりに、ペインが積んだ `TabCommand` を取り出して覚える。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::super::tests_support::DemoPort;
use super::*;
use crate::bridge::{TabInfo, Target};
use crate::pane::{Key, Mode, Pane};
use crate::pane_view::{Draw, LIGHT, draw_list, layout};

fn tab(id: i64, title: &str, index: i64, window: i64) -> TabInfo {
    TabInfo {
        id,
        window_id: window,
        index,
        title: title.to_owned(),
        favicon: String::new(),
        audible: true,
        muted: false,
        discarded: false,
        frozen: false,
        target: Some(Target {
            frame_id: 0,
            gen_id: format!("g{id}"),
            eid: 1,
            volume: 0.5,
            muted: false,
            paused: false,
            current_time: 0.0,
            duration: crate::bridge::MediaLength::Unknown,
            seekable: false,
            advancing: None,
        }),
        kept: false,
        diag: None,
    }
}

/// Python 版の `tab(tid)` の既定(題名「動画」・index 0・窓 1)。
fn t1(id: i64) -> TabInfo {
    tab(id, "動画", 0, 1)
}

fn with_volume(mut t: TabInfo, v: f64) -> TabInfo {
    t.target.as_mut().unwrap().volume = v;
    t
}

fn with_muted(mut t: TabInfo, m: bool) -> TabInfo {
    t.muted = m;
    t
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Call {
    Volume(i64, f64),
    Mute(i64, bool),
    Activate(i64),
    /// (タブ, 送り先の動画の世代)。
    Play(i64, String),
    Pause(i64, String),
    /// (タブ, 秒を 0.1 に丸めたもの, 相対か)。
    Seek(i64, f64, bool),
    /// SMTC への命令(段階1e-3): (命令, 出所の名前, 秒, 曲名)。Python 版の FakeMedia と同じ形。
    Media(&'static str, String, f64, String),
}

pub(super) struct T {
    pane: Pane,
    port: DemoPort,
    now: Instant,
    calls: Vec<Call>,
    /// 送った命令の番号 → 命令(返事を返すのに使う)。
    sent: HashMap<u64, Call>,
    last_id: u64,
    /// 音量を送った先の動画の世代(掴んだ動画へ送り続けるかの確かめ)。
    volume_gens: Vec<String>,
}

impl T {
    /// Python 版の setUp: タブを2つ(B が index 1、A が index 0)渡してから、キーで開く。
    fn new() -> Self {
        let mut t = T::bare(DemoPort::demo(), true);
        t.set_tabs(vec![tab(11, "B", 1, 1), tab(10, "A", 0, 1)]);
        t.open();
        t
    }

    fn bare(port: DemoPort, enabled: bool) -> Self {
        let mut pane = Pane::new();
        pane.set_tabs_enabled(enabled);
        T {
            pane,
            port,
            now: Instant::now(),
            calls: Vec::new(),
            sent: HashMap::new(),
            last_id: 0,
            volume_gens: Vec::new(),
        }
    }

    fn open(&mut self) {
        self.pane.open(Mode::Key, &mut self.port, self.now);
        self.wait(250);
    }

    /// 窓の側の代わり: 積まれた命令を取り出して覚え、番号を返す。
    fn drain(&mut self) {
        for c in self.pane.take_media_commands() {
            let (op, value) = match c.op {
                crate::smtc::SmtcOp::Toggle => ("toggle", 0.0),
                crate::smtc::SmtcOp::Play(true) => ("play", 0.0),
                crate::smtc::SmtcOp::Play(false) => ("pause", 0.0),
                crate::smtc::SmtcOp::Seek(v) => ("seek", (v * 10.0).round() / 10.0),
            };
            self.last_id += 1;
            self.pane.track_tab_command(self.last_id, &c.key, c.name());
            let call = Call::Media(op, c.aumid.clone(), value, c.track.0.clone());
            self.sent.insert(self.last_id, call.clone());
            self.calls.push(call);
        }
        for c in self.pane.take_tab_commands() {
            let call = match c.op {
                TabOp::Volume(v) => {
                    // 送り先の動画(世代#要素の番号)
                    let to = c
                        .tab
                        .target
                        .as_ref()
                        .map(|t| format!("{}#{}", t.gen_id, t.eid));
                    self.volume_gens.push(to.unwrap_or_default());
                    Call::Volume(c.tab.id, (v * 100.0).round() / 100.0)
                }
                TabOp::Mute(m) => Call::Mute(c.tab.id, m),
                TabOp::Activate => Call::Activate(c.tab.id),
                TabOp::Play(play) => {
                    let gen_id = c.tab.target.as_ref().map(|t| t.gen_id.clone());
                    let gen_id = gen_id.unwrap_or_default();
                    if play {
                        Call::Play(c.tab.id, gen_id)
                    } else {
                        Call::Pause(c.tab.id, gen_id)
                    }
                }
                TabOp::Seek { value, relative } => {
                    Call::Seek(c.tab.id, (value * 10.0).round() / 10.0, relative)
                }
                // タブの例外(段階2e)は、このテストの偽物の音声の窓口ではソロにならないので来ない。
                TabOp::SoloStart | TabOp::SoloRestore(_) => {
                    panic!("タブの例外の命令はここでは来ない: {:?}", c.op)
                }
            };
            self.last_id += 1;
            self.pane
                .track_tab_command(self.last_id, &c.key, c.op.name());
            self.sent.insert(self.last_id, call.clone());
            self.calls.push(call);
        }
    }

    fn wait(&mut self, ms: u64) {
        self.now += Duration::from_millis(ms);
        self.pane.tick(self.now, true, &mut self.port);
        self.drain();
    }

    fn key(&mut self, k: Key) {
        self.pane.key(k, false, &mut self.port, self.now);
        self.drain();
    }

    fn set_tabs(&mut self, tabs: Vec<TabInfo>) {
        self.pane.set_tabs(tabs, self.now);
    }

    fn index(&self, key: &str) -> usize {
        self.pane.rows.iter().position(|r| r.key == key).unwrap()
    }

    fn row(&self, key: &str) -> &crate::pane::PaneRow {
        &self.pane.rows[self.index(key)]
    }

    fn select(&mut self, key: &str) {
        let i = self.index(key);
        self.pane.select(i);
    }

    fn sel_key(&self) -> &str {
        &self.pane.rows[self.pane.sel].key
    }

    /// 最後に送った命令へ、拡張の返事を返す。
    fn reply_last(&mut self, ok: bool, error: &str) {
        let id = self.last_id;
        self.pane.tab_result(id, ok, error, self.now);
    }

    fn after(&self, key: &str, n: usize) -> Vec<String> {
        let o = self.pane.order();
        let i = o.iter().position(|k| *k == key).unwrap();
        o[i + 1..i + 1 + n].iter().map(|s| s.to_string()).collect()
    }

    fn volumes(&self) -> Vec<Call> {
        self.calls
            .iter()
            .filter(|c| matches!(c, Call::Volume(..)))
            .cloned()
            .collect()
    }
}

// ---- TabsPaneTest

#[test]
fn tabs_pane_no_stray_top_level_windows() {
    // Python 版は「タブの行が単独の小さな窓として一瞬出る」不具合(11/18)の確かめ。Rust 版の行は窓ではなく
    // 描くものなので、その不具合自体が起きない。残りの確かめ(畳んだまま足した行は隠れている)を移す。
    let mut t = T::new();
    t.pane.close(t.now);
    t.wait(250);
    t.open();
    t.set_tabs(vec![t1(10), tab(11, "動画", 1, 1), tab(12, "動画", 2, 1)]); // 開いている間に足す
    t.key(Key::Tab);
    t.set_tabs(vec![
        t1(10),
        tab(11, "動画", 1, 1),
        tab(12, "動画", 2, 1),
        tab(13, "動画", 3, 1),
    ]); // 畳んだまま足す
    assert!(t.pane.is_hidden(t.index("tab:13")));
}

#[test]
fn tabs_pane_tabs_nested_under_browser_in_tab_order() {
    let t = T::new();
    assert_eq!(t.after("helium", 2), ["tab:10", "tab:11"]); // 窓とタブの並び順
    assert!(t.row("tab:10").is_tab());
}

#[test]
fn tabs_pane_tab_volume_by_key_and_wheel() {
    let mut t = T::new();
    t.select("tab:10");
    t.key(Key::Right);
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert_eq!(t.calls.last(), Some(&Call::Volume(10, 0.55)));
    assert_eq!(t.port.vol("helium"), 80); // アプリには効かない
    // ホイールも同じ道を通る(Python 版のテスト名の「wheel」の分)
    let i = t.index("tab:10");
    t.pane.wheel_row(i, 120, &mut t.port, t.now);
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert_eq!(t.calls.last(), Some(&Call::Volume(10, 0.57)));
}

#[test]
fn tabs_pane_repeated_changes_send_only_latest() {
    let mut t = T::new();
    t.select("tab:10");
    for _ in 0..6 {
        t.key(Key::Right);
    }
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    let vols = t.volumes();
    assert!(vols.len() <= 2, "{vols:?}"); // 1回ずつは送らない
    assert_eq!(vols.last(), Some(&Call::Volume(10, 0.8))); // 最後の値は必ず届く
}

#[test]
fn tabs_pane_stale_update_does_not_rewind_bar() {
    // 11/18 ユーザー報告: 押しっぱなしの最中に古い値の知らせが届いてバーが巻き戻る
    let mut t = T::new();
    t.select("tab:10");
    for _ in 0..4 {
        t.key(Key::Right);
    }
    assert_eq!(t.row("tab:10").volume, 70);
    t.set_tabs(vec![with_volume(t1(10), 0.55), tab(11, "動画", 1, 1)]); // 遅れて届いた古い値
    assert_eq!(t.row("tab:10").volume, 70);
}

#[test]
fn tabs_pane_external_change_applies_after_hold() {
    let mut t = T::new(); // 自分で動かしていない
    t.set_tabs(vec![with_volume(t1(10), 0.3), tab(11, "動画", 1, 1)]);
    assert_eq!(t.row("tab:10").volume, 30); // YouTube の画面で変えた値などは反映される
    // 自分で動かしたあとも、LOCAL_HOLD が過ぎれば反映される(1c で足した確かめ)
    t.select("tab:10");
    t.key(Key::Right);
    t.wait(LOCAL_HOLD.as_millis() as u64 + 10);
    t.set_tabs(vec![with_volume(t1(10), 0.2), tab(11, "動画", 1, 1)]);
    assert_eq!(t.row("tab:10").volume, 20);
}

#[test]
fn tabs_pane_tab_mute_is_tab_wide() {
    let mut t = T::new();
    t.select("tab:11");
    t.key(Key::M);
    assert_eq!(t.calls.last(), Some(&Call::Mute(11, true)));
    assert!(t.row("tab:11").muted);
}

/// その行のミュートの場所に描くもの(記号か「?」)。
fn mute_text(t: &T, key: &str) -> String {
    let l = layout(&t.pane, 320, 1000, 96);
    let rl = l
        .rows
        .iter()
        .find(|r| t.pane.rows[r.index].key == key)
        .unwrap();
    draw_list(&t.pane, &l, &LIGHT)
        .into_iter()
        .find_map(|d| match d {
            Draw::Text { rect, text, .. } if rect == rl.mute => Some(text),
            _ => None,
        })
        .unwrap()
}

#[test]
fn tabs_pane_missing_tab_shows_unknown_instead_of_last_mute() {
    for muted in [true, false] {
        let mut t = T::new();
        t.set_tabs(vec![with_muted(t1(10), muted)]);
        t.set_tabs(vec![]);
        let row = t.row("tab:10");
        assert!(row.gone);
        assert_eq!(row.badge(), Some(TAB_GONE_BADGE));
        assert_eq!(mute_text(&t, "tab:10"), "?");
        assert!(!row.volume_usable());
        assert_eq!(row.muted, muted); // 最後の値は残す。解除を作らない
        assert!(t.calls.is_empty()); // 表示が変わるだけで、命令は送らない
        // 消えたタブの M は送らない
        t.select("tab:10");
        t.key(Key::M);
        assert!(t.calls.is_empty());
    }
}

#[test]
fn tabs_pane_missing_tab_recovers_latest_mute_and_normal_badge() {
    for muted in [true, false] {
        let mut t = T::new();
        t.set_tabs(vec![with_muted(t1(10), !muted)]);
        let at = t.index("tab:10");
        t.set_tabs(vec![]);
        t.set_tabs(vec![with_muted(t1(10), muted)]);
        assert_eq!(t.index("tab:10"), at); // 同じ行のまま
        let row = t.row("tab:10");
        assert!(!row.gone);
        assert_eq!(row.muted, muted);
        let glyph = if muted {
            crate::pane_view::GLYPH_MUTE
        } else {
            crate::pane_view::GLYPH_VOLUME
        };
        assert_eq!(mute_text(&t, "tab:10"), glyph.to_string());
        assert!(row.volume_usable());
        assert_eq!(row.badge(), None);
        assert!(t.calls.is_empty());
    }
}

#[test]
fn tabs_pane_missing_tab_recovers_current_special_badge_and_controls() {
    let mut t = T::new();
    t.set_tabs(vec![with_muted(t1(10), true)]);
    for (flag, badge) in [
        ("discarded", "休止中"),
        ("frozen", "凍結中"),
        ("kept", "保護"),
    ] {
        t.set_tabs(vec![]);
        let mut fresh = t1(10);
        match flag {
            "discarded" => fresh.discarded = true,
            "frozen" => fresh.frozen = true,
            _ => fresh.kept = true,
        }
        t.set_tabs(vec![fresh]);
        let row = t.row("tab:10");
        assert_eq!(row.badge(), Some(badge));
        assert!(!row.muted);
        assert_eq!(
            mute_text(&t, "tab:10"),
            crate::pane_view::GLYPH_VOLUME.to_string()
        );
        assert!(!row.gone); // ミュートのボタンは使える
        assert_eq!(row.volume_usable(), flag != "discarded");
    }
    assert!(t.calls.is_empty());
}

#[test]
fn tabs_pane_missing_tab_row_is_removed_on_reopen() {
    let mut t = T::new();
    t.set_tabs(vec![with_muted(t1(10), true)]);
    t.set_tabs(vec![]);
    assert_eq!(mute_text(&t, "tab:10"), "?");
    t.pane.close(t.now);
    t.wait(250);
    t.open();
    assert!(!t.pane.order().contains(&"tab:10"));
    assert!(t.calls.is_empty());
}

#[test]
fn tabs_pane_enter_activates_and_closes() {
    let mut t = T::new();
    t.select("tab:11");
    t.key(Key::Enter);
    assert_eq!(t.calls.last(), Some(&Call::Activate(11)));
    // Python 版の FakeTabs は同期でその場で閉じた。本番と同じく、返事を待ってから閉じる。
    assert!(t.pane.is_open());
    t.reply_last(true, "");
    assert!(t.pane.is_closing());
}

#[test]
fn tabs_pane_enter_on_app_row_does_nothing() {
    let mut t = T::new();
    t.select("helium");
    t.key(Key::Enter);
    assert!(t.calls.is_empty());
    assert!(!t.pane.is_closing());
}

#[test]
fn tabs_pane_click_title_activates() {
    let mut t = T::new();
    let i = t.index("tab:10");
    t.pane.click_title(i, t.now);
    t.drain();
    assert_eq!(t.calls.last(), Some(&Call::Activate(10)));
}

#[test]
fn tabs_pane_no_target_disables_slider_but_mute_works() {
    let mut t = T::new();
    let mut no_target = t1(10);
    no_target.target = None;
    t.set_tabs(vec![no_target, t1(11)]);
    assert!(!t.row("tab:10").volume_usable());
    t.select("tab:10");
    t.key(Key::Right);
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert!(t.calls.is_empty());
    t.key(Key::M);
    assert_eq!(t.calls.last(), Some(&Call::Mute(10, true)));
}

#[test]
fn tabs_pane_update_in_place_and_gone() {
    let mut t = T::new();
    t.set_tabs(vec![with_volume(tab(10, "A2", 0, 1), 0.2)]);
    assert_eq!(t.row("tab:10").name, "A2");
    assert_eq!(t.row("tab:10").volume, 20);
    assert!(t.row("tab:11").gone);
    assert!(t.pane.order().contains(&"tab:11")); // 開いている間は行を残す
}

#[test]
fn tabs_pane_new_tab_goes_after_existing_tabs() {
    let mut t = T::new();
    t.set_tabs(vec![t1(10), tab(11, "動画", 1, 1), tab(5, "new", 0, 0)]);
    // 開いている間は並び替えない
    assert_eq!(t.after("helium", 3), ["tab:10", "tab:11", "tab:5"]);
}

#[test]
fn tabs_pane_disconnect_marks_tabs_gone() {
    let mut t = T::new();
    t.pane.set_connected(true);
    assert!(t.pane.ext_status().unwrap().contains("接続中"));
    t.pane.set_connected(false);
    t.set_tabs(vec![]); // 切れたら空の一覧が届く(BridgeService)
    assert!(t.pane.ext_status().unwrap().contains("未接続"));
    assert!(t.pane.rows.iter().filter(|r| r.is_tab()).all(|r| r.gone));
}

#[test]
fn tabs_pane_refresh_does_not_touch_tab_rows() {
    let mut t = T::new();
    let apps = t.port.apps.clone();
    t.pane.apply_apps(&apps);
    assert!(!t.row("tab:10").gone);
}

#[test]
fn tabs_pane_meters_skip_tab_rows() {
    let mut t = T::new();
    t.port.levels.insert("helium".to_owned(), 0.9);
    t.port.levels.insert("tab:10".to_owned(), 0.9); // 値があっても、タブの行には出さない
    t.pane.update_meters(&mut t.port);
    assert_eq!(crate::pane::lit(t.row("tab:10").level), 0);
    // メーターも描かない(1本目の棒の場所に何も描いていない)
    let l = layout(&t.pane, 320, 1000, 96);
    let rl = l
        .rows
        .iter()
        .find(|r| t.pane.rows[r.index].key == "tab:10")
        .unwrap();
    let bars = draw_list(&t.pane, &l, &LIGHT)
        .into_iter()
        .filter(|d| matches!(d, Draw::Fill { rect, .. } if rect.left >= rl.meter.left && rect.right <= rl.meter.right && rect.top >= rl.meter.top && rect.bottom <= rl.meter.bottom))
        .count();
    assert_eq!(bars, 0);
}

#[test]
fn tabs_pane_tab_key_collapses_and_navigation_skips() {
    let mut t = T::new();
    t.select("helium");
    t.key(Key::Tab);
    assert!(t.pane.is_hidden(t.index("tab:10")));
    t.key(Key::Down);
    assert!(!t.sel_key().starts_with(TAB_PREFIX));
    t.key(Key::Tab);
    assert!(!t.pane.is_hidden(t.index("tab:10")));
}

#[test]
fn tabs_pane_collapse_moves_selection_off_hidden_tab() {
    let mut t = T::new();
    t.select("tab:11");
    t.key(Key::Tab);
    assert_eq!(t.sel_key(), "helium");
}

#[test]
fn tabs_pane_reopen_rebuilds_without_gone_tabs() {
    let mut t = T::new();
    t.set_tabs(vec![t1(10)]);
    t.key(Key::Escape);
    t.wait(250);
    t.open();
    assert!(!t.pane.order().contains(&"tab:11"));
}

// ---- SyntheticBrowserTest

#[test]
fn synthetic_browser_tabs_without_browser_session_get_parent_row() {
    let mut port = DemoPort::demo();
    port.apps.retain(|a| a.key == "spotify");
    let mut t = T::bare(port, true);
    t.set_tabs(vec![t1(1)]);
    t.open();
    assert_eq!(t.after(BROWSER_SYNTHETIC_KEY, 1), ["tab:1"]);
    assert!(!t.row(BROWSER_SYNTHETIC_KEY).volume_usable()); // 音量は操作できない
    let apps = t.port.apps.clone();
    t.pane.apply_apps(&apps);
    assert!(t.pane.order().contains(&BROWSER_SYNTHETIC_KEY));
}

#[test]
fn synthetic_browser_no_tabs_ctl_means_no_tab_rows() {
    let mut t = T::bare(DemoPort::demo(), false);
    t.set_tabs(vec![t1(1)]);
    t.open();
    assert!(!t.pane.order().iter().any(|k| k.starts_with(TAB_PREFIX)));
    assert_eq!(t.pane.ext_status(), None);
}

// ---- PinTest(タブの分)

#[test]
fn pin_pinned_stays_after_tab_activate_and_front() {
    let mut t = T::new();
    t.pane.set_pinned(true);
    t.select("tab:10");
    t.key(Key::Enter);
    assert_eq!(t.calls, [Call::Activate(10)]);
    t.reply_last(true, "");
    assert!(!t.pane.is_closing());
    // 後半(1e-1 で足した): アプリの行の Enter で窓を前に出しても、固定中は閉じない
    t.select("spotify");
    let effects = t.pane.key(Key::Enter, false, &mut t.port, t.now);
    let i = t.index("spotify");
    assert!(effects.contains(&crate::pane::Effect::Front(i)));
    t.pane.front_result(i, true, t.now);
    assert!(!t.pane.is_closing());
}

// ---- 1c で新しく書いた決まり

#[test]
fn activation_waits_for_result_and_ignores_focus_loss() {
    // ブラウザが前に出てペインのフォーカスが外れても、タブへ移動の返事を待つ間は閉じない。
    let mut t = T::new();
    t.pane.activation(true, t.now);
    t.select("tab:10");
    t.key(Key::Enter);
    t.pane.activation(false, t.now);
    assert!(t.pane.is_open());
    t.key(Key::Enter); // 待っている間の2回目は送らない
    assert_eq!(t.calls, [Call::Activate(10)]);
    t.reply_last(false, "gone");
    assert!(t.pane.is_open()); // 失敗なら閉じない
    assert_eq!(
        t.row("tab:10").note.as_ref().map(|n| n.text.as_str()),
        Some("ページが変わりました。最新の状態を取り直します")
    );
}

#[test]
fn tab_command_failure_note_and_success_clears() {
    let mut t = T::new();
    t.select("tab:10");
    t.key(Key::M);
    t.reply_last(false, "timeout");
    assert_eq!(
        t.row("tab:10").note.as_ref().map(|n| n.text.as_str()),
        Some("タブから応答がありません(凍結中かも)。題名を押すとタブへ移動します")
    );
    t.key(Key::M);
    t.reply_last(true, "");
    assert_eq!(t.row("tab:10").note, None);
}

#[test]
fn real_browser_takes_over_synthetic_parent() {
    let mut port = DemoPort::demo();
    let helium = port
        .apps
        .iter()
        .find(|a| a.key == "helium")
        .cloned()
        .unwrap();
    port.apps.retain(|a| a.key == "spotify");
    let mut t = T::bare(port, true);
    t.set_tabs(vec![t1(1)]);
    t.open();
    let at = t.index(BROWSER_SYNTHETIC_KEY);
    let mut apps = t.port.apps.clone();
    apps.push(helium);
    t.pane.apply_apps(&apps);
    assert_eq!(t.index("helium"), at); // 仮の親の場所を引き継ぐ
    assert_eq!(t.after("helium", 1), ["tab:1"]);
    assert!(!t.pane.order().contains(&BROWSER_SYNTHETIC_KEY));
}

#[test]
fn dragging_keeps_sending_to_grabbed_video() {
    // 掴んでいる間に操作対象の動画が変わっても、掴んだときの動画へ送り続ける(SPEC §5)。
    let mut t = T::new();
    let i = t.index("tab:10");
    t.pane.drag_start(i, 40, &mut t.port, t.now);
    let mut other = t1(10);
    other.target.as_mut().unwrap().gen_id = "other".to_owned();
    t.set_tabs(vec![other, tab(11, "動画", 1, 1)]);
    t.pane.drag_move(30, &mut t.port, t.now);
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert_eq!(t.calls.last(), Some(&Call::Volume(10, 0.3)));
    assert_eq!(t.volume_gens.last().map(String::as_str), Some("g10#1")); // 掴んだときの動画
    // 離したあとは、いまの対象へ送る
    t.pane.drag_end();
    t.select("tab:10");
    t.key(Key::Right);
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert_eq!(t.volume_gens.last().map(String::as_str), Some("other#1"));
}

#[test]
fn tab_volume_is_sent_at_most_every_tab_send() {
    // 押しっぱなし(20ms ごとに →)でも、TAB_SEND(60ms)ごとに最後の値だけ送る。
    let mut t = T::new();
    t.select("tab:10");
    for _ in 0..6 {
        t.key(Key::Right);
        t.wait(20);
    }
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    let vols = t.volumes();
    assert!(vols.len() <= 3, "{vols:?}");
    assert_eq!(vols.last(), Some(&Call::Volume(10, 0.8)));
}

#[test]
fn tab_volume_is_not_sent_once_the_tab_is_discarded() {
    let mut t = T::new();
    t.select("tab:10");
    t.key(Key::Right);
    let mut discarded = t1(10);
    discarded.discarded = true;
    t.set_tabs(vec![discarded, tab(11, "動画", 1, 1)]); // 送る前に休止した
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert!(t.volumes().is_empty());
}

#[test]
fn ext_status_shows_protocol_mismatch() {
    let mut t = T::new();
    t.pane.set_connected(true);
    t.pane.set_protocol_ok(Some(false));
    assert_eq!(t.pane.ext_status(), Some(crate::bridge::ERR_PROTO));
    t.pane.set_protocol_ok(Some(true));
    assert_eq!(t.pane.ext_status(), Some("拡張: 接続中"));
}

#[test]
fn collapsed_tab_rows_take_no_space() {
    let mut t = T::new();
    t.select("helium");
    let before = layout(&t.pane, 320, 1000, 96);
    t.key(Key::Tab);
    let after = layout(&t.pane, 320, 1000, 96);
    assert!(!after.rows.iter().any(|r| t.pane.rows[r.index].is_tab()));
    assert_eq!(after.rows.len(), before.rows.len() - 2);
    // 次の行(spotify)は、タブの2行ぶん上がる
    let top = |l: &crate::pane_view::Layout| {
        l.rows
            .iter()
            .find(|r| t.pane.rows[r.index].key == "spotify")
            .unwrap()
            .rect
            .top
    };
    assert!(top(&after) < top(&before));
}

mod media;
mod order;
mod parent;
mod play;
