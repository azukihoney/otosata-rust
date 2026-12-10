//! Python 版 `tests/test_2_master_solo.py` の MasterTest(`master_`)。全体の音量の行と出力先の一覧(段階2a)。
//!
//! 偽の窓口は同期(命令はその場で効き、結果は `deliver()` で渡す)。Python 版の FakeBackend と同じく、
//! 出力機器は「ヘッドホン (デモ)」(既定)と「スピーカー (デモ)」の2つ。

use super::*;
use crate::audio::MASTER_KEY;

fn open() -> T {
    T::open_with(Mode::Key, FakePort::with_devices())
}

/// 見えている行の key(畳んだ出力先の一覧・組の中は含まない)。
fn visible(t: &T) -> Vec<String> {
    (0..t.pane.rows.len())
        .filter(|i| !t.pane.is_hidden(*i))
        .map(|i| t.pane.rows[i].key.clone())
        .collect()
}

fn select(t: &mut T, key: &str) {
    t.pane.sel = t.index(key);
}

/// 窓口の値で更新する(本番の `AudioEvent::Changed`)。
fn refresh(t: &mut T) {
    t.pane.audio_changed(&mut t.port);
}

fn master(t: &T) -> &PaneRow {
    t.row(MASTER_KEY)
}

#[test]
fn master_row_on_top_with_device_name() {
    let t = open();
    assert_eq!(t.pane.rows[0].key, MASTER_KEY);
    assert_eq!(master(&t).name, "ヘッドホン (デモ)");
    assert_eq!(master(&t).volume, 60);
    assert_eq!(master(&t).badge(), Some(DEVICES_CLOSED_BADGE));
    // 最初に選ぶのは一番上のアプリ(全体の行は ↑ で選べる)
    assert_eq!(t.sel_key(), "helium");
    // 全体にはソロを付けない(ソロは段階2b): ここでは、アプリの行ではないことだけ確かめる
    assert!(master(&t).is_master() && !master(&t).is_system);
}

#[test]
fn master_up_selects_master_and_keys_change_master() {
    let mut t = open();
    t.key(Key::Up);
    assert_eq!(t.sel_key(), MASTER_KEY); // 畳んだ出力先は飛ばす
    t.key(Key::Right);
    assert!((t.port.master_volume - 0.65).abs() < 1e-6);
    t.key(Key::M);
    t.deliver();
    assert!(t.port.master_muted);
    assert!(master(&t).muted);
    // アプリには効かない
    let vols: Vec<i32> = ["helium", "spotify", "game", "zoom", "system"]
        .iter()
        .map(|k| t.port.vol(k))
        .collect();
    assert_eq!(vols, [80, 55, 30, 100, 60]);
    assert!(!t.port.muted("helium"));
}

#[test]
fn master_enter_opens_device_list() {
    let mut t = open();
    select(&mut t, MASTER_KEY);
    t.key(Key::Enter);
    assert_eq!(
        visible(&t)[..4],
        [MASTER_KEY, "dev:dev-a", "dev:dev-b", SOUND_SETTINGS_KEY]
    );
    assert_eq!(t.row("dev:dev-a").device, Some(true)); // いまの出力先の印
    assert_eq!(t.row("dev:dev-b").device, Some(false));
    assert_eq!(master(&t).badge(), Some(DEVICES_OPEN_BADGE));
    t.key(Key::Enter);
    assert!(t.pane.is_hidden(t.index("dev:dev-a")));
}

#[test]
fn master_click_name_opens_device_list() {
    let mut t = open();
    let l = crate::pane_view::layout(&t.pane, 320, 900, 96);
    let rl = l.rows.iter().find(|r| r.index == 0).unwrap();
    let (x, y) = (rl.name.left + 2, (rl.name.top + rl.name.bottom) / 2);
    let hit = crate::pane_view::hit_test(&l, x, y);
    assert_eq!(hit, Some(crate::pane_view::Hit::Devices(0)));
    t.pane.toggle_devices();
    assert!(!t.pane.is_hidden(t.index("dev:dev-b")));
    // 一覧の行を押すと、その機器へ切り替える
    let l = crate::pane_view::layout(&t.pane, 320, 900, 96);
    let i = t.index("dev:dev-b");
    let rl = l.rows.iter().find(|r| r.index == i).unwrap();
    let hit = crate::pane_view::hit_test(&l, rl.rect.left + 40, (rl.rect.top + rl.rect.bottom) / 2);
    assert_eq!(hit, Some(crate::pane_view::Hit::Device(i)));
}

#[test]
fn master_switch_device() {
    let mut t = open();
    t.pane.toggle_devices();
    select(&mut t, "dev:dev-b");
    t.key(Key::Enter);
    t.deliver();
    assert_eq!(t.port.master.as_ref().unwrap().device_id, "dev-b");
    assert_eq!(master(&t).name, "スピーカー (デモ)");
    assert!(t.pane.is_hidden(t.index("dev:dev-b"))); // 切り替えたら畳む
    assert_eq!(t.row("dev:dev-b").device, Some(true)); // 印が付け替わる
    assert_eq!(t.row("dev:dev-a").device, Some(false));
    assert_eq!(t.sel_key(), MASTER_KEY); // 選んでいた行は隠れたので全体へ
    assert!(!t.pane.is_closing());
}

#[test]
fn master_switch_failure_shows_note_and_keeps_list() {
    let mut t = open();
    t.port.switch_ok = false; // 非公開の仕組みが壊れた想定
    t.pane.toggle_devices();
    let i = t.index("dev:dev-b");
    t.pane.choose_device(i, &mut t.port, t.now);
    t.deliver();
    assert_eq!(t.port.master.as_ref().unwrap().device_id, "dev-a");
    let note = master(&t).note.as_ref().unwrap().text.clone();
    assert!(note.contains("サウンド設定"), "{note}");
    assert!(!t.pane.is_hidden(t.index("dev:dev-b")));
}

#[test]
fn master_sound_settings_row_opens_windows_settings() {
    let mut t = open();
    t.pane.toggle_devices();
    select(&mut t, SOUND_SETTINGS_KEY);
    let effects = t.pane.key(Key::Enter, false, &mut t.port, t.now);
    assert!(effects.contains(&Effect::OpenSoundSettings));
    assert!(t.pane.is_closing());
    assert_eq!(t.port.master.as_ref().unwrap().device_id, "dev-a");
}

#[test]
fn master_external_change_and_unplug() {
    let mut t = open();
    t.port.master_volume = 0.2;
    t.port.sync();
    refresh(&mut t);
    assert_eq!(master(&t).volume, 20);
    assert!(!master(&t).gone);
    t.port.devs.clear(); // 出力機器が抜かれた
    t.port.sync();
    refresh(&mut t);
    assert!(master(&t).gone);
    assert!(!master(&t).volume_usable());
}

#[test]
fn master_meter() {
    let mut t = open();
    t.port.master_level = 0.6;
    t.pane.update_meters(&mut t.port);
    assert_eq!(crate::pane::lit(master(&t).level), 4);
}

#[test]
fn master_device_list_closed_on_reopen() {
    let mut t = open();
    t.pane.toggle_devices();
    t.key(Key::Escape);
    t.wait(250);
    t.pane.open(Mode::Key, &mut t.port, t.now);
    t.wait(250);
    assert!(t.pane.is_hidden(t.index("dev:dev-a")));
}

#[test]
fn master_no_device_no_master_row() {
    let mut t = open();
    t.port.devs.clear();
    t.port.sync();
    t.key(Key::Escape);
    t.wait(250);
    t.pane.open(Mode::Key, &mut t.port, t.now);
    t.wait(250);
    assert!(!t.pane.order().contains(&MASTER_KEY));
    assert!(!t.pane.order().iter().any(|k| k.starts_with(DEV_PREFIX)));
}

// ---- Python に無い確かめ(段階2a で書いた判断)----

#[test]
fn master_appears_while_open_goes_on_top_and_keeps_selection() {
    // 開いたときに出力機器が無く、開いている間につながった(Python 版の refresh の _add_master)。
    let mut port = FakePort::with_devices();
    let devs = std::mem::take(&mut port.devs);
    port.sync();
    let mut t = T::open_with(Mode::Key, port);
    assert!(!t.pane.order().contains(&MASTER_KEY));
    select(&mut t, "spotify");
    t.port.devs = devs;
    t.port.sync();
    refresh(&mut t);
    assert_eq!(t.pane.rows[0].key, MASTER_KEY);
    assert_eq!(t.sel_key(), "spotify");
    // 新しく現れたアプリは、鳴っている組の最後(全体の行と一覧のぶんずれても、組の見出しの上)
    t.port.all.push(AppInfo {
        key: "new".to_owned(),
        name: "AAA New".to_owned(),
        exe: String::new(),
        volume: 0.5,
        muted: false,
        active: true,
        session_count: 1,
        is_system: false,
        ids: Default::default(),
    });
    t.port.sync();
    refresh(&mut t);
    let order = t.pane.order();
    let new = order.iter().position(|k| *k == "new").unwrap();
    assert_eq!(order[new + 1], GROUP_KEY);
}

#[test]
fn master_device_rows_follow_the_list_and_keep_selection() {
    let mut t = open();
    t.pane.toggle_devices();
    select(&mut t, "dev:dev-b");
    t.port.devs.push(crate::audio::Device {
        id: "dev-bt".to_owned(),
        name: "Earbuds".to_owned(),
        is_default: false,
    });
    t.port.sync();
    refresh(&mut t);
    assert_eq!(
        visible(&t)[..5],
        [
            MASTER_KEY,
            "dev:dev-a",
            "dev:dev-b",
            "dev:dev-bt",
            SOUND_SETTINGS_KEY
        ]
    );
    assert_eq!(t.sel_key(), "dev:dev-b");
    // 選んでいた機器が無くなったら、全体の行を選ぶ
    t.port.devs.retain(|d| d.id != "dev-b");
    t.port.sync();
    refresh(&mut t);
    assert_eq!(t.sel_key(), MASTER_KEY);
    // 新しいアプリは、まだ鳴っている組の最後に入る(一覧の行の数が変わっても、ずれない)
    let order = t.pane.order();
    assert_eq!(
        order[order.iter().position(|k| *k == "spotify").unwrap() + 1],
        GROUP_KEY
    );
}

#[test]
fn master_device_rows_ignore_volume_mute_and_wheel() {
    let mut t = open();
    t.pane.toggle_devices();
    select(&mut t, "dev:dev-b");
    let before = t.port.last_id;
    t.key(Key::Right);
    t.key(Key::M);
    let i = t.index("dev:dev-b");
    t.pane.wheel_row(i, 120, &mut t.port, t.now);
    assert_eq!(t.port.last_id, before); // 何も頼まない
}

#[test]
fn master_failed_switch_hint_is_added_once_and_only_for_devices() {
    let mut t = open();
    t.port.switch_ok = false;
    t.pane.toggle_devices();
    let i = t.index("dev:dev-b");
    t.pane.choose_device(i, &mut t.port, t.now);
    let results = std::mem::take(&mut t.port.results);
    for (id, status) in results {
        t.pane
            .command_result(id, status, "切り替えに失敗しました", &mut t.port, t.now);
    }
    let note = master(&t).note.as_ref().unwrap().text.clone();
    assert_eq!(note, format!("切り替えに失敗しました{DEVICE_FAIL_HINT}"));
}

#[test]
fn master_list_stays_open_when_no_app_has_audio() {
    // アプリの音声が1つも無い間も、届いた空の一覧で作り直さない(作り直すと、開いた一覧が1秒ごとに畳まれる)。
    let mut port = FakePort::with_devices();
    port.all.clear();
    port.sync();
    let mut t = T::open_with(Mode::Key, port);
    t.pane.toggle_devices();
    select(&mut t, "dev:dev-b");
    refresh(&mut t);
    assert!(t.pane.devices_open);
    assert_eq!(t.sel_key(), "dev:dev-b");
}

#[test]
fn master_volume_keeps_latest_input_while_result_is_pending() {
    // アプリの行と同じく、結果を待つ間は、届いた古い値で全体の音量を戻さない(Python 版の held)。
    let mut t = open();
    select(&mut t, MASTER_KEY);
    t.key(Key::Right); // 65 を頼んだ(結果はまだ渡さない)
    t.port.master_volume = 0.2; // その間に届いた値は古い
    t.port.sync();
    refresh(&mut t);
    assert_eq!(master(&t).volume, 65);
    t.deliver();
    t.port.master_volume = 0.2;
    t.port.sync();
    refresh(&mut t);
    assert_eq!(master(&t).volume, 20); // 結果が届いた後は、届いた値を出す
}

// test_endpoint_restore_durable.ReturnNoteTest.test_success_note_once のうち、ほかの知らせと並んだときの分
#[test]
fn return_note_seen_hides_only_its_own_part() {
    use crate::audio_worker::RETURN_NOTE;
    let mut t = open();
    t.port.restore = RETURN_NOTE.to_owned();
    refresh(&mut t);
    assert!(t.pane.status.contains(RETURN_NOTE));
    t.key(Key::Escape); // 見せたので、次からは隠す
    t.wait(250);
    t.pane.open(Mode::Key, &mut t.port, t.now);
    assert!(!t.pane.status.contains(RETURN_NOTE));
    // ほかの知らせと並んでいるときは、ほかの知らせだけを出す
    t.port.restore = format!("再起動後のミュートも、ソロ解除時に戻します / {RETURN_NOTE}");
    refresh(&mut t);
    assert!(
        t.pane.status.contains("再起動後のミュートも"),
        "{}",
        t.pane.status
    );
    assert!(!t.pane.status.contains(RETURN_NOTE));
    // 知らせが消えたら、次に出たときはまた見せる
    t.port.restore.clear();
    refresh(&mut t);
    t.port.restore = RETURN_NOTE.to_owned();
    refresh(&mut t);
    assert!(t.pane.status.contains(RETURN_NOTE));
}
