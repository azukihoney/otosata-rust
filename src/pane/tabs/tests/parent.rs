//! Python 版 `tests/test_quit_browser.py` の BrowserParentTest(段階2f)。ブラウザの音声がまだ無い間はタブの行の
//! 仮の親(`browser:helium`)を出し、本物のブラウザの音声が現れたら、その場所・タブ・選択・状態を引き継ぐ。
//! `test_quit_hides_pane_and_stops_delayed_ui_commands` は、常駐の `QuitAction::CloseInputs`(ペインの窓を捨てる)
//! にあたる(Win32 の側なので、ここでは確かめない)。

use super::*;
use crate::pane::tab_solo::TabSoloPhase;

/// ブラウザの音声が無く、タブが2つある形で開く(Python 版の setUp: アプリは other だけ)。
fn setup() -> (T, AppInfo) {
    let mut port = DemoPort::demo();
    let helium = port
        .apps
        .iter()
        .find(|a| a.key == "helium")
        .cloned()
        .unwrap();
    port.apps.retain(|a| a.key == "spotify"); // Python 版の "other"
    let mut t = T::bare(port, true);
    let mut no_target = tab(11, "tab2", 1, 1);
    no_target.target = None;
    t.set_tabs(vec![tab(10, "tab", 0, 1), no_target]);
    t.open();
    (t, helium)
}

/// 本物のブラウザの音声が現れた(Python 版の `appear`)。
fn appear(t: &mut T, helium: &AppInfo, muted: bool) {
    t.port.apps.push(AppInfo {
        muted,
        ..helium.clone()
    });
    let apps = t.port.apps.clone();
    t.pane.apply_apps(&apps);
}

/// 仮の親が消えて、本物のブラウザの行の下にタブが並んでいる。
fn check_parent(t: &T) {
    assert!(!t.pane.order().contains(&BROWSER_SYNTHETIC_KEY));
    let browsers: Vec<&str> = t
        .pane
        .rows
        .iter()
        .filter(|r| !r.is_tab() && is_browser(&r.name, &r.exe))
        .map(|r| r.key.as_str())
        .collect();
    assert_eq!(browsers, ["helium"]);
    assert_eq!(t.after("helium", 2), ["tab:10", "tab:11"]);
}

// test_quit_browser.BrowserParentTest.test_synthetic_becomes_real_preserving_tabs_and_selected_parent
#[test]
fn browser_parent_synthetic_becomes_real_preserving_tabs_and_selected_parent() {
    let (mut t, helium) = setup();
    let old_at = t.index(BROWSER_SYNTHETIC_KEY);
    t.pane.sel = old_at;
    let now = t.now;
    t.pane
        .set_note("tab:10", "retained", (crate::pane::OpKind::Tab, 0), now);
    appear(&mut t, &helium, true);
    check_parent(&t);
    assert_eq!(t.pane.sel, old_at);
    assert_eq!(t.sel_key(), "helium");
    assert_eq!(
        t.row("tab:10").note.as_ref().map(|n| n.text.as_str()),
        Some("retained")
    );
    assert!(!t.row("helium").gone);
    assert_eq!(t.row("helium").volume, 80);
}

// test_quit_browser.BrowserParentTest.test_non_browser_session_keeps_synthetic_parent_and_its_tabs
#[test]
fn browser_parent_non_browser_session_keeps_synthetic_parent_and_its_tabs() {
    let (mut t, _) = setup();
    let mpv = AppInfo {
        key: "mpv".to_owned(),
        name: "mpv".to_owned(),
        exe: String::new(),
        volume: 0.7,
        muted: false,
        active: true,
        session_count: 1,
        is_system: false,
        ids: Default::default(),
    };
    t.port.apps.push(mpv);
    let apps = t.port.apps.clone();
    t.pane.apply_apps(&apps);
    assert!(t.pane.order().contains(&BROWSER_SYNTHETIC_KEY));
    assert!(t.row(BROWSER_SYNTHETIC_KEY).gone);
    assert_eq!(t.after(BROWSER_SYNTHETIC_KEY, 2), ["tab:10", "tab:11"]);
    assert_eq!(t.row("mpv").name, "mpv");
    assert!(!t.row("mpv").gone);
    assert_eq!(t.row("mpv").volume, 70);
}

// test_quit_browser.BrowserParentTest.test_tab_selection_collapse_and_solo_look_survive
#[test]
fn browser_parent_tab_selection_collapse_and_solo_look_survive() {
    let (mut t, helium) = setup();
    t.select("tab:10");
    t.pane.solo_key = Some("spotify".to_owned());
    t.key(Key::Tab); // 畳む
    assert!(t.pane.collapsed());
    appear(&mut t, &helium, true);
    check_parent(&t);
    assert!(t.pane.collapsed());
    assert!(t.pane.is_hidden(t.index("tab:10")));
    assert!(t.row("tab:10").dimmed);
    assert!(t.row("helium").dimmed);
    assert_eq!(t.pane.solo_key.as_deref(), Some("spotify"));
}

// test_quit_browser.BrowserParentTest.test_visible_tab_selection_survives
#[test]
fn browser_parent_visible_tab_selection_survives() {
    let (mut t, helium) = setup();
    t.select("tab:11");
    appear(&mut t, &helium, true);
    check_parent(&t);
    assert_eq!(t.sel_key(), "tab:11");
}

// test_quit_browser.BrowserParentTest.test_open_pane_tab_updates_use_real_parent
#[test]
fn browser_parent_open_pane_tab_updates_use_real_parent() {
    let (mut t, helium) = setup();
    t.select("tab:11");
    appear(&mut t, &helium, true);
    let mut tabs: Vec<TabInfo> = t
        .pane
        .rows
        .iter()
        .filter_map(|r| r.tab.as_ref().map(|x| x.info.clone()))
        .collect();
    let mut new_tab = tab(12, "new", 2, 1);
    new_tab.target = None;
    tabs.push(new_tab);
    t.set_tabs(tabs);
    check_parent(&t);
    assert_eq!(t.after("helium", 3), ["tab:10", "tab:11", "tab:12"]);
    assert_eq!(t.sel_key(), "tab:11");
    assert!(!t.pane.is_hidden(t.index("tab:12")));
}

// test_quit_browser.BrowserParentTest.test_silent_membership_and_tab_exception_state_survive
#[test]
fn browser_parent_silent_membership_and_tab_exception_state_survive() {
    let (mut t, helium) = setup();
    let i = t.index(BROWSER_SYNTHETIC_KEY);
    t.pane.rows[i].silent = true;
    t.pane.group_open = true;
    let first = tab(10, "tab", 0, 1);
    t.pane
        .set_tab_solo_for_test(TabSoloPhase::Active, first, BROWSER_SYNTHETIC_KEY, 7);
    appear(&mut t, &helium, false);
    check_parent(&t);
    assert!(t.row("helium").silent); // 組の中のまま
    assert_eq!(t.pane.tab_solo_target(), (Some("helium"), Some(10), 7)); // 例外は本物を指す
    assert_eq!(t.pane.tab_solo_phase(), TabSoloPhase::Active);
    assert!(!t.row("tab:10").dimmed);
}

// test_quit_browser.BrowserParentTest.test_disappearance_keeps_one_gone_parent_and_reappearance_revives
#[test]
fn browser_parent_disappearance_keeps_one_gone_parent_and_reappearance_revives() {
    let (mut t, helium) = setup();
    appear(&mut t, &helium, true);
    let at = t.index("helium");
    t.port.apps.retain(|a| a.key != "helium");
    let apps = t.port.apps.clone();
    t.pane.apply_apps(&apps);
    let tabs: Vec<TabInfo> = t
        .pane
        .rows
        .iter()
        .filter_map(|r| r.tab.as_ref().map(|x| x.info.clone()))
        .collect();
    t.set_tabs(tabs.clone());
    check_parent(&t);
    assert!(t.row("helium").gone);
    appear(&mut t, &helium, true);
    check_parent(&t);
    assert_eq!(t.index("helium"), at);
    assert!(!t.row("helium").gone);
}

// test_quit_browser.BrowserParentTest.test_repeated_tab_updates_do_not_duplicate_synthetic
#[test]
fn browser_parent_repeated_tab_updates_do_not_duplicate_synthetic() {
    let (mut t, _) = setup();
    let tabs: Vec<TabInfo> = t
        .pane
        .rows
        .iter()
        .filter_map(|r| r.tab.as_ref().map(|x| x.info.clone()))
        .collect();
    t.set_tabs(tabs.clone());
    t.set_tabs(tabs);
    let n = t
        .pane
        .order()
        .iter()
        .filter(|k| **k == BROWSER_SYNTHETIC_KEY)
        .count();
    assert_eq!(n, 1);
}
