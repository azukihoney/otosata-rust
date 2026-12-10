//! Python 版 `tests/test_1e.py` の、並びと窓の分(段階1e-1):
//! `GroupTest` → `group_`、`BrowserGroupTest` → `browser_group_`、`FrontTest` → `front_`、
//! `PinnedTabVolumeTest` → `pinned_tab_volume_`。
//! あわせて `tests/test_1e_r35.py` の `SeekR35Test` → `seek_r35_`(タブのシークのまとめ方)。
//! SMTC の分(`MatchTest`・`MediaTest` など)は 1e-2・1e-3。

use crate::audio::AppInfo;
use crate::pane::playback::SEEK_SEND;
use crate::pane::{Effect, GROUP_KEY, PLAYING_BADGE};

use super::*;

fn mk(key: &str, name: &str, active: bool, system: bool) -> AppInfo {
    AppInfo {
        key: key.to_owned(),
        name: name.to_owned(),
        exe: String::new(),
        volume: 0.5,
        muted: false,
        active,
        session_count: 1,
        is_system: system,
        ids: Default::default(),
    }
}

/// Python 版の PaneBase.apps(全体の音量の行は段階2)。
fn base_apps() -> Vec<AppInfo> {
    vec![
        mk("helium", "Helium", true, false),
        mk("mpv", "mpv", true, false),
        mk("zoom", "Zoom", false, false),
        mk("game", "Game", false, false),
        mk("system", "システム音", false, true),
    ]
}

fn base() -> T {
    let mut t = T::bare(DemoPort::with_apps(base_apps()), true);
    t.open();
    t
}

fn visible(t: &T) -> Vec<String> {
    (0..t.pane.rows.len())
        .filter(|i| !t.pane.is_hidden(*i))
        .map(|i| t.pane.rows[i].key.clone())
        .collect()
}

fn reopen(t: &mut T) {
    t.key(Key::Escape);
    t.wait(250);
    t.open();
}

fn group_label(t: &T) -> String {
    let l = layout(&t.pane, 320, 1000, 96);
    let i = t.index(GROUP_KEY);
    let rl = l.rows.iter().find(|r| r.index == i).unwrap();
    draw_list(&t.pane, &l, &LIGHT)
        .into_iter()
        .find_map(|d| match d {
            Draw::Text { rect, text, .. } if rect.top == rl.rect.top => Some(text),
            _ => None,
        })
        .unwrap()
}

fn app<'a>(t: &'a mut T, key: &str) -> &'a mut AppInfo {
    t.port.apps.iter_mut().find(|a| a.key == key).unwrap()
}

fn refresh(t: &mut T) {
    let apps = t.port.apps.clone();
    t.pane.apply_apps(&apps);
}

// ---- GroupTest

#[test]
fn group_layout() {
    let t = base();
    assert_eq!(visible(&t), ["helium", "mpv", GROUP_KEY, "system"]);
    let label = group_label(&t);
    assert!(label.contains("音声プロセス(無音/停止)"), "{label}");
    assert!(label.contains("(2)"), "{label}");
}

#[test]
fn group_sounding_row_stays_in_group_with_badge_until_reopen() {
    let mut t = base();
    t.pane.toggle_group();
    let original: Vec<String> = t.pane.order().iter().map(|s| s.to_string()).collect();
    app(&mut t, "game").active = true;
    t.port.levels.insert("game".to_owned(), 0.9);
    refresh(&mut t);
    t.pane.update_meters(&mut t.port);
    assert_eq!(t.pane.order(), original);
    assert!(t.row("game").silent);
    assert_eq!(t.row("game").badge(), Some(PLAYING_BADGE));
    assert_eq!(crate::pane::lit(t.row("game").level), 4);
    assert_eq!(t.row("zoom").badge(), None);
    app(&mut t, "game").active = false;
    refresh(&mut t);
    assert_eq!(t.row("game").badge(), None);
    app(&mut t, "game").active = true;
    reopen(&mut t);
    assert!(!t.row("game").silent);
    assert!(t.index("game") < t.index(GROUP_KEY));
    assert_eq!(t.row("game").badge(), None);
}

#[test]
fn group_enter_and_click_toggle() {
    let mut t = base();
    t.select(GROUP_KEY);
    t.key(Key::Enter);
    assert_eq!(
        visible(&t),
        ["helium", "mpv", GROUP_KEY, "game", "zoom", "system"]
    );
    // 見出しを押す(窓の側は Hit::Group → toggle_group)
    let l = layout(&t.pane, 320, 1000, 96);
    let i = t.index(GROUP_KEY);
    let rl = l.rows.iter().find(|r| r.index == i).unwrap();
    let hit = crate::pane_view::hit_test(&l, rl.rect.left + 20, rl.rect.top + 5);
    assert_eq!(hit, Some(crate::pane_view::Hit::Group(i)));
    t.pane.toggle_group();
    assert_eq!(visible(&t), ["helium", "mpv", GROUP_KEY, "system"]);
}

#[test]
fn group_navigation_skips_folded_rows() {
    let mut t = base();
    t.select(GROUP_KEY);
    t.key(Key::Down);
    assert_eq!(t.sel_key(), "system");
}

#[test]
fn group_keys_on_group_row_do_nothing_else() {
    let mut t = base();
    t.select(GROUP_KEY);
    for k in [Key::M, Key::Right, Key::Space] {
        t.key(k);
    }
    t.pane.key(Key::Right, true, &mut t.port, t.now);
    t.wait(200);
    assert!(t.calls.is_empty());
    assert!(t.port.requests.is_empty()); // 見出しの行には、音量もミュートも頼まない
    assert!(t.port.apps.iter().all(|a| a.volume == 0.5 && !a.muted));
}

#[test]
fn group_header_is_a_short_row() {
    // 見出しの行は、アプリの行より低い(1e-1 で足した確かめ)。
    let t = base();
    let l = layout(&t.pane, 320, 1000, 96);
    let i = t.index(GROUP_KEY);
    let rl = l.rows.iter().find(|r| r.index == i).unwrap();
    assert_eq!(rl.rect.height(), crate::pane_view::GROUP_H);
}

#[test]
fn group_closing_group_moves_selection_off_hidden_row() {
    let mut t = base();
    t.pane.toggle_group();
    t.select("zoom");
    t.pane.toggle_group();
    assert_eq!(t.sel_key(), GROUP_KEY);
}

#[test]
fn group_reopen_keeps_last_state() {
    // 最後に開いた/畳んだ状態を覚えておく(11/19 ユーザー指示)
    let mut t = base();
    let mut seen = Vec::new();
    t.pane.toggle_group();
    seen.extend(t.pane.take_group_toggled());
    reopen(&mut t);
    assert!(t.pane.group_open);
    assert!(!t.pane.is_hidden(t.index("zoom")));
    assert!(group_label(&t).contains('\u{25BE}')); // ▾
    t.pane.toggle_group();
    seen.extend(t.pane.take_group_toggled());
    reopen(&mut t);
    assert!(!t.pane.group_open);
    assert!(t.pane.is_hidden(t.index("zoom")));
    assert_eq!(seen, [true, false]); // 設定に覚えるための知らせ
}

#[test]
fn group_no_group_row_when_all_sounding() {
    let mut t = base();
    for a in &mut t.port.apps {
        a.active = true;
    }
    reopen(&mut t);
    assert!(!t.pane.order().contains(&GROUP_KEY));
    assert_eq!(t.pane.order().last(), Some(&"system"));
}

#[test]
fn group_meters_skip_group_row() {
    let mut t = base();
    t.port.levels.insert("mpv".to_owned(), 0.9);
    t.port.levels.insert(GROUP_KEY.to_owned(), 0.9); // 値があっても、見出しには出さない
    t.pane.update_meters(&mut t.port);
    assert_eq!(crate::pane::lit(t.row("mpv").level), 4);
    assert_eq!(crate::pane::lit(t.row(GROUP_KEY).level), 0);
}

// ---- BrowserGroupTest

fn browser_base() -> T {
    let apps = vec![
        mk("helium", "Helium", false, false),
        mk("zoom", "Zoom", false, false),
        mk("system", "システム音", false, true),
    ];
    let mut t = T::bare(DemoPort::with_apps(apps), true);
    t.open();
    t
}

#[test]
fn browser_group_browser_with_tabs_stays_above_group() {
    let mut t = browser_base();
    t.set_tabs(vec![t1(1)]);
    reopen(&mut t);
    assert_eq!(visible(&t), ["helium", "tab:1", GROUP_KEY, "system"]);
}

#[test]
fn browser_group_tabs_under_folded_browser_are_folded() {
    // 開いている間にタブが来た(ブラウザは畳んだ組の中) → タブも畳んだ組に入る
    let mut t = browser_base();
    t.set_tabs(vec![t1(1)]);
    assert!(t.pane.is_hidden(t.index("tab:1")));
    t.pane.toggle_group();
    assert!(!t.pane.is_hidden(t.index("tab:1")));
}

// ---- FrontTest

#[test]
fn front_enter_brings_app_to_front_and_closes() {
    let mut t = base();
    t.select("mpv");
    let effects = t.pane.key(Key::Enter, false, &mut t.port, t.now);
    let i = t.index("mpv");
    assert_eq!(effects, [Effect::Front(i)]);
    t.pane.front_result(i, true, t.now);
    assert!(t.pane.is_closing());
}

#[test]
fn front_enter_without_window_shows_note() {
    let mut t = base();
    t.select("mpv");
    t.pane.key(Key::Enter, false, &mut t.port, t.now);
    let i = t.index("mpv");
    t.pane.front_result(i, false, t.now);
    assert!(!t.pane.is_closing());
    let note = t.row("mpv").note.as_ref().map(|n| n.text.clone()).unwrap();
    assert!(note.contains("窓が見つかりません"), "{note}");
}

#[test]
fn front_enter_on_system_does_nothing() {
    let mut t = base();
    t.select("system");
    let effects = t.pane.key(Key::Enter, false, &mut t.port, t.now);
    assert!(!effects.iter().any(|e| matches!(e, Effect::Front(_))));
}

// ---- PinnedTabVolumeTest

#[test]
fn pinned_tab_volume_volume_goes_to_target_grabbed() {
    // 掴んでいる間に操作対象の動画が変わっても、掴んだときの動画へ送る(SPEC §5「対象を固定する」)
    let mut t = base();
    let with_eid = |eid: i64| {
        let mut tab = t1(1);
        tab.target.as_mut().unwrap().eid = eid;
        tab.target.as_mut().unwrap().gen_id = "g".to_owned();
        tab
    };
    t.set_tabs(vec![with_eid(1)]);
    let i = t.index("tab:1");
    t.pane.drag_start(i, 50, &mut t.port, t.now);
    t.set_tabs(vec![with_eid(2)]);
    t.pane.drag_move(80, &mut t.port, t.now);
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert_eq!(t.calls.last(), Some(&Call::Volume(1, 0.8)));
    assert_eq!(t.volume_gens.last().map(String::as_str), Some("g#1"));
    t.pane.drag_end();
    let i = t.index("tab:1");
    t.pane.drag_start(i, 60, &mut t.port, t.now);
    t.pane.drag_end();
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert_eq!(t.calls.last(), Some(&Call::Volume(1, 0.6)));
    assert_eq!(t.volume_gens.last().map(String::as_str), Some("g#2")); // 離した後は新しい対象へ
}

// ---- SeekR35Test(タブのシークのまとめ方。時間はテストが進める)

fn seek_base() -> T {
    let mut t = T::bare(DemoPort::demo(), true);
    let mut tab = tab(10, "fixture", 0, 1);
    tab.audible = false;
    let target = tab.target.as_mut().unwrap();
    target.gen_id = "fixture".to_owned();
    target.paused = true;
    target.current_time = 30.0;
    target.duration = crate::bridge::MediaLength::Seconds(600.0);
    target.seekable = true;
    t.set_tabs(vec![tab]);
    t.open();
    let row = t.row("tab:10");
    assert!(row.play.as_ref().unwrap().can_seek(row.gone));
    assert!(!row.play.as_ref().unwrap().playing());
    assert!(t.calls.is_empty());
    t
}

fn seek(t: &mut T, secs: f64, relative: bool) {
    let i = t.index("tab:10");
    if relative {
        t.pane.seek_relative(i, secs, t.now);
    } else {
        t.pane.seek_absolute(i, secs, t.now);
    }
    t.drain();
}

#[test]
fn seek_r35_seek_batch_timer_is_300ms() {
    assert_eq!(SEEK_SEND, Duration::from_millis(300));
    let mut t = seek_base();
    seek(&mut t, 10.0, true);
    assert_eq!(t.calls, [Call::Seek(10, 10.0, true)]);
    seek(&mut t, 20.0, true);
    assert_eq!(t.calls, [Call::Seek(10, 10.0, true)]); // 溜めている
    t.wait(299);
    assert_eq!(t.calls.len(), 1); // 300ms まではまだ
    t.wait(1);
    assert_eq!(
        t.calls,
        [Call::Seek(10, 10.0, true), Call::Seek(10, 20.0, true)]
    );
}

#[test]
fn seek_r35_absolute_seek_cancels_pending_relative() {
    let mut t = seek_base();
    seek(&mut t, 10.0, true);
    seek(&mut t, 20.0, true);
    assert_eq!(t.calls, [Call::Seek(10, 10.0, true)]);
    seek(&mut t, 100.0, false);
    assert_eq!(
        t.calls,
        [Call::Seek(10, 10.0, true), Call::Seek(10, 100.0, false)]
    );
    t.wait(SEEK_SEND.as_millis() as u64);
    assert_eq!(t.calls.len(), 2); // 溜めていた相対の分は送らない
}

#[test]
fn seek_r35_relative_seek_reservation_survives_until_flush() {
    let mut t = seek_base();
    seek(&mut t, 10.0, true);
    seek(&mut t, 20.0, true);
    assert_eq!(t.calls, [Call::Seek(10, 10.0, true)]);
    t.wait(SEEK_SEND.as_millis() as u64);
    assert_eq!(
        t.calls,
        [Call::Seek(10, 10.0, true), Call::Seek(10, 20.0, true)]
    );
}
