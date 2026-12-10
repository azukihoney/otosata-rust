//! 段階2b: ソロをペインから使うテスト。本物の `AudioService` と偽の backend に、ペインの状態機械をつなぐ。
//!
//! Python 版の `test_2_master_solo` の SoloTest・SoloLookTest・SoloTabTest は、同期の FakeBackend(ペインが
//! 自分でソロを書く古い道)で書かれていた。Rust 版のペインは、ソロもワーカーに頼む道しか持たないので、
//! ここでは本物のワーカーで確かめる。アプリは Python 版の mpv → a、spotify → b、zoom(ミュート)→ c に置き換えた。

use super::*;
use crate::pane::{Key, UNSOLO_FOR_DEVICE_NOTE};
use crate::pane_view::{Draw, Hit, LIGHT, draw_list, hit_test, layout};

fn sel(p: &mut PaneHarness, key: &str) {
    p.pane.sel = p.index(key);
}

fn key(p: &mut PaneHarness, k: Key) {
    p.pane.key(k, false, &mut p.h.s, p.clock);
}

/// ソロを頼んで、結果が届くまで待つ(Python 版の `_on_solo` + 待ち)。
fn solo(p: &mut PaneHarness, key: &str) {
    let i = p.index(key);
    p.pane.toggle_solo(i, &mut p.h.s, p.clock);
    settle(p);
}

fn unsolo(p: &mut PaneHarness) {
    p.pane.unsolo(&mut p.h.s, p.clock);
    settle(p);
}

/// 結果を待っている要求が無くなるまで待つ。
fn settle(p: &mut PaneHarness) {
    assert!(p.until(|p| !p.pane.has_waiting()));
}

fn muted(p: &PaneHarness, token: &str) -> bool {
    lock(&p.h.data).rec(token).unwrap().muted
}

fn mutes(p: &PaneHarness) -> Vec<bool> {
    ["a:1", "b:1", "c:1", "system:1"]
        .iter()
        .map(|t| muted(p, t))
        .collect()
}

fn dimmed(p: &PaneHarness, key: &str) -> bool {
    p.row(key).dimmed
}

// ---- SoloTest ----

// test_2_master_solo.SoloTest.test_solo_mutes_all_others_including_system
#[test]
fn solo_mutes_all_others_including_system() {
    let mut p = PaneHarness::new();
    sel(&mut p, "a");
    key(&mut p, Key::S);
    settle(&mut p);
    assert!(!muted(&p, "a:1"));
    assert!(muted(&p, "b:1"));
    assert!(muted(&p, "system:1"));
    assert!(p.pane.is_solo(p.index("a")));
    assert!(p.until(|p| p.row("b").muted)); // 表示も本当の値に
}

// test_2_master_solo.SoloTest.test_unsolo_restores_only_what_otosata_muted
#[test]
fn solo_unsolo_restores_only_what_otosata_muted() {
    let mut p = PaneHarness::new();
    sel(&mut p, "a");
    key(&mut p, Key::S);
    settle(&mut p);
    key(&mut p, Key::S);
    settle(&mut p);
    assert!(!muted(&p, "b:1"));
    assert!(!muted(&p, "system:1"));
    assert!(muted(&p, "c:1")); // もともとミュートだったものはそのまま
    assert!(!p.pane.is_solo(p.index("a")));
}

// test_2_master_solo.SoloTest.test_unsolo_does_not_override_changes_made_during_solo
#[test]
fn solo_unsolo_does_not_override_changes_made_during_solo() {
    let mut p = PaneHarness::new();
    solo(&mut p, "a");
    lock(&p.h.data).rec("b:1").unwrap().muted = false; // ソロ中にほかで解除された
    solo(&mut p, "a");
    assert!(!muted(&p, "b:1"));
    assert!(!muted(&p, "a:1"));
}

// test_2_master_solo.SoloTest.test_solo_on_muted_row_unmutes_it_and_restores
#[test]
fn solo_on_muted_row_unmutes_it_and_restores() {
    let mut p = PaneHarness::new();
    solo(&mut p, "c");
    assert!(!muted(&p, "c:1"));
    assert!(muted(&p, "a:1"));
    solo(&mut p, "c");
    assert!(muted(&p, "c:1")); // 元はミュートだった
    assert!(!muted(&p, "a:1"));
}

// test_2_master_solo.SoloTest.test_switching_solo_restores_first
#[test]
fn solo_switching_solo_restores_first() {
    let mut p = PaneHarness::new();
    solo(&mut p, "a");
    solo(&mut p, "b");
    assert_eq!(p.pane.solo_key.as_deref(), Some("b"));
    assert!(!muted(&p, "b:1"));
    assert!(muted(&p, "a:1"));
    solo(&mut p, "b");
    assert!(!muted(&p, "a:1"));
    assert!(!muted(&p, "b:1"));
    assert!(muted(&p, "c:1"));
}

// test_2_master_solo.SoloTest.test_button_visibility
#[test]
fn solo_button_visibility() {
    let mut p = PaneHarness::new();
    let l = layout(&p.pane, 320, 1000, 96);
    let a = p.index("a");
    let system = p.index("system");
    let row = |i| l.rows.iter().find(|r| r.index == i).unwrap();
    assert!(row(a).solo.is_some());
    assert!(row(system).solo.is_none());
    assert!(row(p.index(MASTER_KEY)).solo.is_none()); // 全体にもソロは付けない
    let b = row(a).solo.unwrap();
    let hit = hit_test(&l, (b.left + b.right) / 2, (b.top + b.bottom) / 2);
    assert_eq!(hit, Some(Hit::Solo(a)));
    p.pane.toggle_solo(a, &mut p.h.s, p.clock);
    settle(&mut p);
    assert_eq!(p.pane.solo_key.as_deref(), Some("a"));
}

// test_2_master_solo.SoloTest.test_solo_not_on_system_master_or_tab
#[test]
fn solo_not_on_system_master_or_tab() {
    let mut p = PaneHarness::new();
    for k in ["system", MASTER_KEY] {
        sel(&mut p, k);
        key(&mut p, Key::S);
    }
    assert!(!p.pane.has_waiting()); // 頼みもしない
    assert_eq!(p.pane.solo_key, None);
    assert_eq!(mutes(&p), [false, false, true, false]);
}

// test_2_master_solo.SoloTest.test_solo_survives_reopen
#[test]
fn solo_survives_reopen() {
    let mut p = PaneHarness::new();
    solo(&mut p, "a");
    p.close();
    p.reopen();
    assert!(p.pane.is_solo(p.index("a")));
    solo(&mut p, "a");
    assert!(!muted(&p, "b:1"));
}

// test_2_master_solo.SoloTest.test_unsolo_when_not_soloed_is_noop
#[test]
fn solo_unsolo_when_not_soloed_is_noop() {
    let mut p = PaneHarness::new();
    unsolo(&mut p);
    assert_eq!(mutes(&p), [false, false, true, false]);
    assert!(lock(&p.h.data).mute_writes.is_empty());
}

// test_2_master_solo.SoloTest.test_gone_app_skipped_on_restore
#[test]
fn solo_gone_app_skipped_on_restore() {
    let mut p = PaneHarness::new();
    solo(&mut p, "a");
    lock(&p.h.data).remove("b:1");
    unsolo(&mut p); // 消えたアプリがあっても落ちない
    assert_eq!(p.pane.solo_key, None);
    assert!(!muted(&p, "system:1"));
}

// ---- SoloLookTest(ソロ中は、ソロの行以外で黙っている行を薄くする。11/19 ユーザー指示)----

// test_2_master_solo.SoloLookTest.test_dims_quiet_rows_only_during_solo
#[test]
fn solo_look_dims_quiet_rows_only_during_solo() {
    let mut p = PaneHarness::new();
    let keys = ["a", "b", "c", "system"];
    assert!(!keys.iter().any(|k| dimmed(&p, k)));
    solo(&mut p, "a");
    assert!(p.until(|p| dimmed(p, "b")));
    assert!(!dimmed(&p, "a"));
    assert!(dimmed(&p, "c")); // もともとミュート(黙っている)
    assert!(dimmed(&p, "system"));
    assert!(!dimmed(&p, MASTER_KEY)); // 全体は薄くしない
    solo(&mut p, "a");
    assert!(p.until(|p| !keys.iter().any(|k| dimmed(p, k))));
}

// test_2_master_solo.SoloLookTest.test_manually_unmuted_row_is_not_dimmed
#[test]
fn solo_look_manually_unmuted_row_is_not_dimmed() {
    let mut p = PaneHarness::new();
    solo(&mut p, "a");
    lock(&p.h.data).rec("b:1").unwrap().muted = false; // ソロ中に手で解除(本当に鳴っている)
    p.refresh();
    assert!(!dimmed(&p, "b"));
}

// test_2_master_solo.SoloLookTest.test_new_app_during_solo_is_not_dimmed
#[test]
fn solo_look_new_app_during_solo_is_not_dimmed() {
    let mut p = PaneHarness::new();
    solo(&mut p, "a");
    lock(&p.h.data).add("new:1", "new", 0.5);
    p.refresh();
    assert!(!dimmed(&p, "new"));
}

// test_2_master_solo.SoloLookTest.test_look_survives_reopen
// (test_look_survives_reopen_without_extension も同じ: Rust 版は拡張の有無で並べ方の道が分かれない)
#[test]
fn solo_look_survives_reopen() {
    let mut p = PaneHarness::new();
    solo(&mut p, "a");
    p.close();
    p.reopen();
    assert!(dimmed(&p, "b"));
    assert!(!dimmed(&p, "a"));
}

// test_2_master_solo.SoloLookTest.test_dimmed_row_is_drawn_lighter
#[test]
fn solo_look_dimmed_row_is_drawn_lighter() {
    // 印だけでなく、実際に描く色が薄いこと(つまみの色で比べる)
    let mut p = PaneHarness::new();
    solo(&mut p, "a");
    assert!(p.until(|p| dimmed(p, "b")));
    let l = layout(&p.pane, 320, 1000, 96);
    let draws = draw_list(&p.pane, &l, &LIGHT);
    let handle = |key: &str| {
        let i = p.index(key);
        let rl = l.rows.iter().find(|r| r.index == i).unwrap();
        draws
            .iter()
            .find_map(|d| match d {
                Draw::Ellipse { rect, color }
                    if rect.top >= rl.slider.top - 8 && rect.bottom <= rl.slider.bottom + 8 =>
                {
                    Some(*color)
                }
                _ => None,
            })
            .unwrap()
    };
    let dist = |a: u32, b: u32| {
        (0..3)
            .map(|i| (((a >> (i * 8)) & 0xFF) as i32 - ((b >> (i * 8)) & 0xFF) as i32).abs())
            .sum::<i32>()
    };
    let (solo, dim) = (handle("a"), handle("b"));
    assert!(
        (dist(dim, LIGHT.bg) as f32) < dist(solo, LIGHT.bg) as f32 * 0.7,
        "{solo:06x} {dim:06x}"
    );
}

// ---- SoloTabTest ----

fn tab_info(id: i64) -> crate::bridge::TabInfo {
    crate::bridge::TabInfo {
        id,
        window_id: 1,
        index: 0,
        title: "動画".to_owned(),
        favicon: String::new(),
        audible: true,
        muted: false,
        discarded: false,
        frozen: false,
        target: Some(crate::bridge::Target {
            frame_id: 0,
            gen_id: "g".to_owned(),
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

/// ブラウザ(Helium)の音声と、そのタブ1つ。
fn with_browser_tab() -> PaneHarness {
    let h = Harness::new();
    lock(&h.data).add("helium:1", "helium", 0.5);
    let mut p = PaneHarness::new_with(h, |pane, now| {
        pane.set_tabs_enabled(true);
        pane.set_tabs(vec![tab_info(1)], now);
    });
    assert!(p.until(|p| p.pane.rows.iter().any(|r| r.key == "tab:1")));
    p
}

// test_2_master_solo.SoloTabTest.test_tabs_dim_with_quiet_browser
#[test]
fn solo_tab_tabs_dim_with_quiet_browser() {
    let mut p = with_browser_tab();
    solo(&mut p, "a");
    assert!(p.until(|p| dimmed(p, "tab:1")));
    solo(&mut p, "a");
    solo(&mut p, "helium"); // ブラウザがソロならタブは薄くしない
    assert!(p.until(|p| p.row("helium").key == "helium" && !dimmed(p, "tab:1")));
    assert!(dimmed(&p, "b"));
}

// test_2_master_solo.SoloTabTest.test_tab_rows_have_no_solo
#[test]
fn solo_tab_rows_have_no_solo() {
    let mut p = with_browser_tab();
    let t = p.index("tab:1");
    assert!(!p.pane.solo_usable(t));
    sel(&mut p, "tab:1");
    key(&mut p, Key::S);
    assert!(!p.pane.has_waiting());
    assert_eq!(p.pane.solo_key, None);
}

// ---- PaneAsyncTest のソロの分 ----

// test_audio_worker.PaneAsyncTest.test_gui_open_volume_mute_solo_and_device_results(ソロの分)
#[test]
fn pane_async_gui_open_solo_results() {
    let mut p = PaneHarness::new();
    let a = p.index("a");
    p.pane.toggle_solo(a, &mut p.h.s, p.clock);
    assert!(p.until(|p| p.pane.solo_key.as_deref() == Some("a")));
    p.pane.unsolo(&mut p.h.s, p.clock);
    assert!(p.until(|p| p.pane.solo_key.is_none()));
}

// test_audio_worker.PaneAsyncTest.test_repeated_solo_keys_queue_toggle_and_restore
#[test]
fn pane_async_repeated_solo_keys_queue_toggle_and_restore() {
    let mut p = PaneHarness::new();
    let gate = p.h.gate_capture();
    let a = p.index("a");
    p.pane.toggle_solo(a, &mut p.h.s, p.clock);
    assert!(p.until(|_| gate.entered()));
    p.pane.toggle_solo(a, &mut p.h.s, p.clock); // 結果を待たずにもう一度
    gate.open();
    settle(&mut p);
    assert_eq!(p.h.s.solo_key(), None);
    assert!(!muted(&p, "b:1"));
}

// ---- DeviceSwitchTest(test_open_regroup。11/21 PC-A の D: 切り替える前にソロを解く)----

/// 既定を替えると、元の出力先のセッションが終わる(Windows の D の形)。
fn expiring() -> PaneHarness {
    let h = Harness::new();
    lock(&h.data).expire_on_switch = true;
    PaneHarness::with(h)
}

fn choose(p: &mut PaneHarness, id: &str) {
    let i = p.index(&format!("dev:{id}"));
    p.pane.choose_device(i, &mut p.h.s, p.clock);
}

fn master_is(p: &PaneHarness, id: &str) -> bool {
    p.h.s.master().is_some_and(|m| m.device_id == id)
}

fn order_index(p: &PaneHarness, what: (&str, &str)) -> Option<usize> {
    lock(&p.h.data)
        .order
        .iter()
        .position(|(k, v)| (*k, v.as_str()) == what)
}

fn solo_a(p: &mut PaneHarness) {
    solo(p, "a");
    assert_eq!(p.pane.solo_key.as_deref(), Some("a"));
    assert!(muted(p, "b:1"));
}

// test_open_regroup.DeviceSwitchTest.test_unsolo_before_switch
#[test]
fn device_switch_unsolo_before_switch() {
    let mut p = expiring();
    solo_a(&mut p);
    choose(&mut p, "dev-b");
    assert!(p.until(|p| master_is(p, "dev-b")));
    assert_eq!(p.h.s.solo_key(), None);
    // 元の機器の b を戻してから切り替える
    let unmute = order_index(&p, ("mute", "b:1 false")).unwrap();
    let device = order_index(&p, ("device", "dev-b")).unwrap();
    assert!(unmute < device);
    assert!(p.until(|p| p.pane.status.contains("ソロを解きました")));
    assert!(p.pane.status.contains(UNSOLO_FOR_DEVICE_NOTE));
}

// test_open_regroup.DeviceSwitchTest.test_switch_while_solo_start_is_pending_unsolos_first
#[test]
fn device_switch_while_solo_start_is_pending_unsolos_first() {
    // R2(11/21 査読): S の結果が届く前に一覧から切り替えても、先にソロを解く
    let mut p = expiring();
    let gate = Arc::new(Gate::default());
    lock(&p.h.data).mute_gate = Some(Arc::clone(&gate));
    let a = p.index("a");
    p.pane.toggle_solo(a, &mut p.h.s, p.clock);
    assert!(p.until(|_| gate.entered())); // ソロの書き込みの途中(結果はまだ GUI に届いていない)
    assert_eq!(p.h.s.solo_key(), None);
    choose(&mut p, "dev-b");
    gate.open();
    assert!(p.until(|p| master_is(p, "dev-b")));
    assert_eq!(p.h.s.solo_key(), None);
    let unmute = order_index(&p, ("mute", "b:1 false")).unwrap();
    let device = order_index(&p, ("device", "dev-b")).unwrap();
    assert!(unmute < device);
}

// test_open_regroup.DeviceSwitchTest.test_reselect_while_unsolo_is_pending_switches_once_to_the_last_choice
#[test]
fn device_switch_reselect_while_unsolo_is_pending_switches_once_to_the_last_choice() {
    // F1(11/24 査読): 解除の結果待ちに選び直したら、先の選択を送らず最後の1件だけ
    let mut p = expiring();
    solo_a(&mut p);
    let gate = Arc::new(Gate::default());
    {
        let mut d = lock(&p.h.data);
        d.mute_gate = Some(Arc::clone(&gate));
        d.mute_gate_value = Some(false); // 解除の書き込みだけ待たせる
    }
    choose(&mut p, "dev-b");
    assert!(p.until(|_| gate.entered())); // 解除の書き込みの途中
    choose(&mut p, "dev-a"); // 選び直す(元の機器)
    gate.open();
    assert!(p.until(|p| order_index(p, ("device", "dev-a")).is_some()));
    thread::sleep(Duration::from_millis(300));
    p.step();
    assert_eq!(order_index(&p, ("device", "dev-b")), None);
    assert!(master_is(&p, "dev-a"));
    assert_eq!(p.h.s.solo_key(), None);
    assert_eq!(p.h.count(CommandStatus::Failed), 0);
}

// test_open_regroup.DeviceSwitchTest.test_failed_unsolo_does_not_switch
#[test]
fn device_switch_failed_unsolo_does_not_switch() {
    let mut p = expiring();
    solo_a(&mut p);
    lock(&p.h.data).fail.insert("b:1".to_owned());
    choose(&mut p, "dev-b");
    assert!(p.until(|p| p.h.count(CommandStatus::Failed) > 0));
    thread::sleep(Duration::from_millis(300));
    p.step();
    assert_eq!(order_index(&p, ("device", "dev-b")), None);
    assert!(master_is(&p, "dev-a"));
    assert_eq!(p.h.s.solo_key(), Some("a"));
    // 解けなかった解除を、切り替えのために何度も頼み直さない(1回だけ)
    let tries = lock(&p.h.data)
        .order
        .iter()
        .filter(|(k, v)| *k == "mute" && v == "b:1 false")
        .count();
    assert_eq!(tries, 1);
    assert!(!p.pane.status.contains("ソロを解きました"));
}

// test_open_regroup.DeviceSwitchTest.test_switch_without_solo_is_unchanged
#[test]
fn device_switch_without_solo_is_unchanged() {
    let mut p = expiring();
    choose(&mut p, "dev-b");
    assert!(p.until(|p| master_is(p, "dev-b")));
    assert!(!lock(&p.h.data).order.iter().any(|(k, _)| *k == "mute"));
    assert!(!p.pane.status.contains("ソロ"));
}

// ---- CoreIdentityTest の残り ----

// test_audio_worker.CoreIdentityTest.test_unused_handles_release_preserves_solo_ownership
#[test]
fn core_identity_unused_handles_release_preserves_solo_ownership() {
    // Python 版は CoreAudioBackend.release_unused が「生きている + 持ち続ける」を残すことを見る。
    // Rust 版は、その「持ち続ける」(ソロの所有記録の token)をエンジンが渡していることを見る
    // (残し方そのものは core_audio の release_unused。COM の参照なので、ここでは偽の backend で)。
    let (mut e, data) = engine();
    super::solo(&mut e, &data, "a").unwrap();
    e.capture().unwrap();
    let owned = lock(&data).last_owned.clone();
    assert_eq!(
        owned,
        HashSet::from(["b:1".to_owned(), "system:1".to_owned()])
    );
    e.restore().unwrap();
    e.capture().unwrap(); // 戻しきった後の取得では、もう持ち続けない
    assert!(lock(&data).last_owned.is_empty());
}

#[test]
fn engine_incomplete_enumeration_keeps_ownership() {
    // 列挙が途中で欠けたら、消えたと決めつけない: 戻さず、所有記録も残す(解けたことにしない)。
    let (mut e, data) = engine();
    super::solo(&mut e, &data, "a").unwrap();
    lock(&data).incomplete = true;
    assert_eq!(e.restore(), Ok(false));
    assert_eq!(e.undo.len(), 2);
    assert_eq!(e.solo_key.as_deref(), Some("a"));
    lock(&data).incomplete = false;
    assert_eq!(e.restore(), Ok(true));
}

#[test]
fn engine_solo_does_not_take_ownership_of_already_quiet_sessions() {
    // もともと黙っている行(c)は、ソロで書かない・持たない(戻すときにも触らない)。
    let (mut e, data) = engine();
    super::solo(&mut e, &data, "a").unwrap();
    let owned: Vec<&str> = e.undo.keys().map(String::as_str).collect();
    assert_eq!(owned, ["b:1", "system:1"]);
    e.restore().unwrap();
    assert!(!lock(&data).mute_writes.iter().any(|(t, _)| t == "c:1"));
}

#[test]
fn engine_restore_never_writes_when_token_identity_changed() {
    // token が同じでも、読み直した中身(行・系統)が所有記録と違えば書かない。記録も消さない(解けたことにしない)。
    let (mut e, data) = engine();
    super::solo(&mut e, &data, "a").unwrap();
    lock(&data)
        .identifiers
        .insert("b:1".to_owned(), "other".to_owned());
    assert_eq!(e.restore(), Ok(false));
    assert!(lock(&data).rec("b:1").unwrap().muted);
    assert!(e.undo.contains_key("b:1"));
    assert!(
        !lock(&data)
            .mute_writes
            .iter()
            .any(|(t, v)| t == "b:1" && !v)
    );
}

#[test]
fn device_switch_after_late_solo_result_still_unsolos_first() {
    // 期限を過ぎた(「確認中」)ソロも、取り消しではない。結果が届くまで切り替えを待ち、先にソロを解く。
    let mut p = expiring();
    let gate = Arc::new(Gate::default());
    lock(&p.h.data).mute_gate = Some(Arc::clone(&gate));
    let a = p.index("a");
    p.pane.toggle_solo(a, &mut p.h.s, p.clock);
    assert!(p.until(|p| p.h.count(CommandStatus::Pending) > 0)); // 期限(150ms)を過ぎた
    choose(&mut p, "dev-b");
    gate.open();
    assert!(p.until(|p| master_is(p, "dev-b")));
    assert_eq!(p.h.s.solo_key(), None);
    let unmute = order_index(&p, ("mute", "b:1 false")).unwrap();
    let device = order_index(&p, ("device", "dev-b")).unwrap();
    assert!(unmute < device);
}

#[test]
fn solo_tab_browser_solo_muted_by_hand_keeps_tabs_bright() {
    // ブラウザ自身がソロのときは、ソロで黙らせたのではない。手でミュートしても、タブは薄くしない
    // (Python 版 SoloTabMuteTest.test_browser_solo_then_muted_by_hand_is_left_alone の見た目の分)。
    let mut p = with_browser_tab();
    solo(&mut p, "helium");
    p.mute("helium");
    assert!(p.until(|p| p.row("helium").muted));
    assert!(!dimmed(&p, "tab:1"));
    assert!(!dimmed(&p, "helium"));
}

#[test]
fn engine_device_switch_is_logged_with_solo_state() {
    // 12/06 の手確認で、切り替えた瞬間がログから追えなかった。結果とソロの有無を1行残す。
    let (mut e, data) = engine();
    let req = request(&data, Op::Device("dev-b".to_owned()), MASTER_KEY);
    assert_eq!(e.execute(&req), Ok(true));
    assert!(
        e.take_log()
            .contains(&"device switch: result=ok solo=false".to_owned())
    );
}
