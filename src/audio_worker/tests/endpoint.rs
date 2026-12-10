//! 段階2d: ソロ中に出力先が替わったとき・戻ったとき。
//!
//! - Python 版 `tests/test_solo_endpoint.py` のうち、タブの例外に関係しない分(タブの分は段階2e)。
//! - Python 版 `tests/test_endpoint_restore_durable.py` の全部(ReturnTest・BackgroundTest・ReturnNoteTest)。
//!
//! 偽の backend の「durable」(Python 版 DurableBackend): 別の出力先にいる間にミュートを外すと、古い参照からは
//! 「鳴る」と読めるのに、元の出力先へ戻ると Windows はミュートを覚えている(11/21 PC-A)。

use super::*;
use crate::pane::{ENDPOINT_UNSOLO_NOTE, Pane};

// ---- 道具 ----

/// 機器を抜いた/替えたときの形: 既定が替わり、各アプリが新しい出力先にセッションを作る(Python 版 `move_to`)。
/// 元の出力先のセッションは消えずに残る(11/21 PC-A の B で、切断中の解除が効いた)。
fn move_to(data: &Arc<Mutex<Data>>, endpoint: &str) {
    let mut d = lock(data);
    d.endpoint = endpoint.to_owned();
    if endpoint.is_empty() {
        return;
    }
    let copies: Vec<(String, Rec)> = d
        .sessions
        .iter()
        .filter(|(_, r)| r.endpoint == "dev-a" && r.key != "system")
        .map(|(t, r)| {
            let prefix = t.split(':').next().unwrap();
            (
                format!("{prefix}:{endpoint}"),
                Rec {
                    muted: false,
                    endpoint: endpoint.to_owned(),
                    ..r.clone()
                },
            )
        })
        .collect();
    d.sessions.extend(copies);
}

fn muted(data: &Arc<Mutex<Data>>, token: &str) -> bool {
    lock(data).rec(token).unwrap().muted
}

/// その token へ、その値を書こうとした回数(失敗した書き込みも数える)。
fn writes(data: &Arc<Mutex<Data>>, token: &str, value: bool) -> usize {
    let want = format!("{token} {value}");
    lock(data)
        .order
        .iter()
        .filter(|(k, v)| *k == "mute" && *v == want)
        .count()
}

/// ペインを開かないまま、本番と同じ道で結果を受け取る(背景の取り直しも本物)。
struct Closed {
    h: Harness,
    pane: Pane,
}

impl Closed {
    fn new(h: Harness) -> Self {
        Closed {
            h,
            pane: Pane::new(),
        }
    }

    fn step(&mut self) {
        let now = Instant::now();
        self.h.s.tick_background(now);
        for event in self.h.s.pump() {
            match &event {
                AudioEvent::Changed => {
                    self.pane.audio_changed(&mut self.h.s);
                }
                AudioEvent::Command { id, status, error } => {
                    self.pane
                        .command_result(*id, *status, error, &mut self.h.s, now);
                }
                _ => {}
            }
            self.h.events.push(event);
        }
    }

    fn until_ms(&mut self, ms: u64, cond: impl Fn(&Self) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_millis(ms);
        loop {
            self.step();
            if cond(self) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn until(&mut self, cond: impl Fn(&Self) -> bool) -> bool {
        self.until_ms(3000, cond)
    }

    /// 決まった時間、流し続ける(背景の取り直しを何回か通す)。
    fn run_for(&mut self, ms: u64) {
        self.until_ms(ms, |_| false);
    }

    fn done(&mut self, id: u64) {
        assert!(self.until(|c| c.h.has(id, CommandStatus::Done)));
    }

    /// ソロの解除が実際に頼まれた回数(ワーカーのログの「solo release」から、ソロを始めたときの分を除く)。
    fn releases(&self) -> usize {
        self.h
            .events
            .iter()
            .filter(|e| matches!(e, AudioEvent::Log(l) if l.starts_with("solo release")))
            .count()
    }

    fn solo_a(&mut self) {
        let id = self.h.s.request(Op::Solo, "a");
        self.done(id);
        assert_eq!(self.h.s.solo_key(), Some("a"));
        assert_eq!(self.h.s.solo().endpoint, "dev-a");
        assert!(muted(&self.h.data, "b:1"));
    }
}

// ---- test_solo_endpoint ----

// test_solo_endpoint.EngineTest.test_solo_records_its_endpoint
#[test]
fn solo_endpoint_engine_records_its_endpoint() {
    let (mut e, data) = engine();
    assert_eq!(super::solo(&mut e, &data, "a"), Ok(true));
    assert_eq!(e.solo_endpoint, "dev-a");
}

// test_solo_endpoint.PaneEndpointTest.test_endpoint_change_unsolos_and_restores_old_endpoint
#[test]
fn solo_endpoint_change_unsolos_and_restores_old_endpoint() {
    let mut c = Closed::new(Harness::new());
    c.solo_a();
    let before = c.releases();
    move_to(&c.h.data, "dev-b");
    // 本物の背景の取り直しで気づく(ペインは閉じたまま)
    assert!(c.until(|c| c.h.s.solo_key().is_none()));
    assert!(!muted(&c.h.data, "b:1")); // 元の出力先のミュートを戻した
    assert!(!muted(&c.h.data, "b:dev-b")); // 新しい出力先には書いていない
    assert_eq!(writes(&c.h.data, "b:dev-b", true), 0);
    assert!(
        c.pane.status.contains(ENDPOINT_UNSOLO_NOTE),
        "{}",
        c.pane.status
    );
    assert!(!c.pane.is_visible());
    assert_eq!(c.releases() - before, 1);
}

// test_solo_endpoint.PaneEndpointTest.test_no_endpoint_waits_and_return_keeps_solo
#[test]
fn solo_endpoint_no_endpoint_waits_and_return_keeps_solo() {
    let mut c = Closed::new(Harness::new());
    c.solo_a();
    let before = c.releases();
    move_to(&c.h.data, ""); // 出力機器が1つも無い間
    c.run_for(2500);
    assert_eq!(c.releases(), before);
    assert_eq!(c.h.s.solo_key(), Some("a"));
    move_to(&c.h.data, "dev-a"); // 同じ機器に戻った
    c.run_for(2500);
    assert_eq!(c.releases(), before);
    assert_eq!(c.h.s.solo_key(), Some("a"));
    assert!(muted(&c.h.data, "b:1"));
    assert!(!c.pane.status.contains("出力先が替わった"));
}

// test_solo_endpoint.PaneEndpointTest.test_failed_unsolo_is_not_retried_every_poll
#[test]
fn solo_endpoint_failed_unsolo_is_not_retried_every_poll() {
    let mut c = Closed::new(Harness::new());
    c.solo_a();
    let before = c.releases();
    lock(&c.h.data).fail.insert("b:1".to_owned()); // 元の出力先へ書けない
    move_to(&c.h.data, "dev-b");
    assert!(c.until(|c| c.releases() > before));
    let polls = lock(&c.h.data).calls.len();
    c.run_for(2500); // 背景の取り直し(1秒ごと)を2回以上通す
    assert!(lock(&c.h.data).calls.len() > polls + 2);
    assert_eq!(c.releases() - before, 1);
    assert_eq!(c.h.s.solo_key(), Some("a")); // 記録は残っている
    assert!(!c.pane.status.contains("ソロを解きました")); // 解けていないのに解いたと言わない
}

// test_solo_endpoint.PaneEndpointTest.test_open_pane_shows_note_and_next_solo_clears_it
#[test]
fn solo_endpoint_open_pane_shows_note_and_next_solo_clears_it() {
    let mut p = PaneHarness::new();
    let a = p.index("a");
    p.pane.toggle_solo(a, &mut p.h.s, p.clock);
    assert!(p.until(|p| p.pane.solo_key.as_deref() == Some("a")));
    move_to(&p.h.data, "dev-b");
    assert!(p.until(|p| p.pane.status.contains("ソロを解きました")));
    assert_eq!(p.pane.solo_key, None);
    assert!(!p.pane.is_solo(p.index("a")));
    let a = p.index("a");
    p.pane.toggle_solo(a, &mut p.h.s, p.clock); // 新しい出力先でかけ直す
    assert!(p.until(|p| p.pane.solo_key.as_deref() == Some("a") && !p.pane.has_waiting()));
    assert_eq!(p.h.s.solo().endpoint, "dev-b");
    assert!(muted(&p.h.data, "b:dev-b"));
    assert!(!p.pane.status.contains("出力先が替わった"));
    let a = p.index("a");
    p.pane.toggle_solo(a, &mut p.h.s, p.clock); // 手で解いたときに、前の知らせを出し直さない
    assert!(p.until(|p| p.pane.solo_key.is_none()));
    assert!(!p.pane.status.contains("出力先が替わった"));
}

// test_solo_endpoint.PaneEndpointTest.test_switching_device_from_pane_unsolos_before_switch
#[test]
fn solo_endpoint_switching_device_from_pane_unsolos_before_switch() {
    let mut p = PaneHarness::new();
    let a = p.index("a");
    p.pane.toggle_solo(a, &mut p.h.s, p.clock);
    assert!(p.until(|p| p.pane.solo_key.as_deref() == Some("a") && !p.pane.has_waiting()));
    let releases = |p: &PaneHarness| {
        p.h.events
            .iter()
            .filter(|e| matches!(e, AudioEvent::Log(l) if l.starts_with("solo release")))
            .count()
    };
    let before = releases(&p);
    let i = p.index("dev:dev-b");
    p.pane.choose_device(i, &mut p.h.s, p.clock);
    assert!(
        p.until(|p| p.h.s.solo_key().is_none()
            && p.h.s.master().is_some_and(|m| m.device_id == "dev-b"))
    );
    assert!(!muted(&p.h.data, "b:1"));
    thread::sleep(Duration::from_millis(300));
    p.step();
    // 切り替える前に解いた(1回)。後から自動ではもう解かない
    assert_eq!(releases(&p) - before, 1);
    assert!(!p.pane.status.contains(ENDPOINT_UNSOLO_NOTE));
}

// test_solo_endpoint.PaneEndpointTest.test_closing_pane_drops_note
#[test]
fn solo_endpoint_closing_pane_drops_note() {
    let mut p = PaneHarness::new();
    let a = p.index("a");
    p.pane.toggle_solo(a, &mut p.h.s, p.clock);
    assert!(p.until(|p| p.pane.solo_key.as_deref() == Some("a")));
    move_to(&p.h.data, "dev-b");
    assert!(p.until(|p| p.pane.status.contains("ソロを解きました")));
    p.close();
    p.reopen(); // 開き直した直後(取り直しの前)に、前の文字が見えない
    assert!(!p.pane.status.contains("出力先が替わった"));
}

// test_solo_endpoint.BrowserFamilyEndpointTest.test_external_unmute_during_solo_still_blocks
#[test]
fn solo_endpoint_external_unmute_during_solo_still_blocks() {
    // 対照: 例外を使わず、Otosata 以外がブラウザのミュートを外したら、これまでどおり止める
    let mut h = Harness::new();
    {
        let mut d = lock(&h.data);
        d.rec("b:1").unwrap().key = r"c:\apps\helium\chrome.exe".to_owned();
        d.identifiers
            .insert("b:1".to_owned(), "browser-session".to_owned());
    }
    h.s.poll(PollKind::State);
    assert!(h.until(|h| h.s.polls.is_empty()));
    let id = h.s.request(Op::Solo, "a");
    assert!(h.until(|h| h.has(id, CommandStatus::Done)));
    lock(&h.data).rec("b:1").unwrap().muted = false; // ほかのミキサーで外した
    let id = h.s.request(Op::Unsolo, "a");
    assert!(h.until(|h| h.has(id, CommandStatus::Done)));
    assert!(h.events.iter().any(|e| matches!(e, AudioEvent::Log(l)
        if l.contains("solo restore blocked") && l.contains("external unmute"))));
}

// ---- test_endpoint_restore_durable の ReturnTest(エンジンを同期で呼ぶ)----

fn durable(held: bool) -> (AudioEngine, Arc<Mutex<Data>>) {
    let (e, data) = engine();
    {
        let mut d = lock(&data);
        d.durable = true;
        d.durable_held = held;
        d.id_prefix = Some("session:".to_owned());
    }
    (e, data)
}

/// ソロ → 別の出力先へ → そこで解く(Python 版の `prepare`)。
fn prepare(held: bool) -> (AudioEngine, Arc<Mutex<Data>>) {
    let (mut e, data) = durable(held);
    assert_eq!(super::solo(&mut e, &data, "a"), Ok(true));
    lock(&data).endpoint = "dev-b".to_owned();
    assert_eq!(e.restore(), Ok(true));
    (e, data)
}

fn back(data: &Arc<Mutex<Data>>) {
    lock(data).endpoint = "dev-a".to_owned();
}

fn clear_writes(data: &Arc<Mutex<Data>>) {
    lock(data).order.clear();
}

fn any_write(data: &Arc<Mutex<Data>>) -> bool {
    lock(data).order.iter().any(|(k, _)| *k == "mute")
}

fn logged(e: &mut AudioEngine, text: &str) -> bool {
    e.take_log().iter().any(|l| l.contains(text))
}

fn identity(key: &str) -> (String, String, String) {
    ("dev-a".to_owned(), key.to_owned(), format!("session:{key}"))
}

// test_endpoint_restore_durable.ReturnTest.test_forget_model_old_read_and_return_read_differ
#[test]
fn return_forget_model_old_read_and_return_read_differ() {
    let (mut e, data) = prepare(false);
    let mut b = TestBackend(Arc::clone(&data));
    assert!(!b.session_value("b:1").unwrap().unwrap().muted);
    back(&data);
    assert!(b.capture().unwrap().sessions[1].muted);
    e.take_log();
    let f = e.capture().unwrap();
    assert!(!muted(&data, "b:1"));
    assert!(!muted(&data, "system:1"));
    assert!(muted(&data, "c:1"));
    assert!(!f.sessions.iter().find(|s| s.key == "b").unwrap().muted);
    assert!(logged(&mut e, "observed=muted writes=1 ok=true"));
    assert!(e.restore_note.contains("出力先が戻ったので"));
}

// test_endpoint_restore_durable.ReturnTest.test_unmuted_return_does_not_write
#[test]
fn return_unmuted_return_does_not_write() {
    let (mut e, data) = prepare(false);
    back(&data);
    {
        let mut d = lock(&data);
        d.rec("b:1").unwrap().muted = false;
        d.rec("system:1").unwrap().muted = false;
    }
    clear_writes(&data);
    e.take_log();
    e.capture().unwrap();
    assert!(!any_write(&data));
    assert!(e.return_checks.is_empty());
    assert!(logged(&mut e, "observed=unmuted writes=0 ok=true"));
    assert!(!e.restore_note.contains("戻しました"));
}

// test_endpoint_restore_durable.ReturnTest.test_one_attempt_even_after_user_remutes
#[test]
fn return_one_attempt_even_after_user_remutes() {
    let (mut e, data) = prepare(false);
    back(&data);
    e.capture().unwrap();
    lock(&data).rec("b:1").unwrap().muted = true;
    clear_writes(&data);
    e.capture().unwrap();
    assert!(muted(&data, "b:1"));
    assert!(!any_write(&data));
}

// test_endpoint_restore_durable.ReturnTest.test_external_mixer_mute_is_accepted_for_this_one_return_only
#[test]
fn return_external_mixer_mute_is_accepted_for_this_one_return_only() {
    let (mut e, data) = prepare(false);
    back(&data);
    lock(&data).rec("b:1").unwrap().muted = true;
    e.capture().unwrap();
    assert!(!muted(&data, "b:1"));
    assert_eq!(writes(&data, "b:1", false), 2);
}

// test_endpoint_restore_durable.ReturnTest.test_manual_m_cancels_before_capture_even_if_rejected
#[test]
fn return_manual_m_cancels_before_capture_even_if_rejected() {
    let (mut e, data) = prepare(false);
    back(&data);
    let req = request(&data, Op::Mute(true), "b");
    lock(&data).fail.insert("b:1".to_owned());
    clear_writes(&data);
    let _ = e.execute(&req);
    assert!(muted(&data, "b:1"));
    assert_eq!(writes(&data, "b:1", false), 0);
    assert!(!e.return_checks.keys().any(|(_, k, _)| k == "b"));
}

// test_endpoint_restore_durable.ReturnTest.test_new_solo_cancels_before_capture
#[test]
fn return_new_solo_cancels_before_capture() {
    let (mut e, data) = prepare(false);
    back(&data);
    clear_writes(&data);
    assert_eq!(e.execute(&request(&data, Op::Solo, "a")), Ok(true));
    assert!(muted(&data, "b:1"));
    assert_eq!(writes(&data, "b:1", false), 0);
    assert!(e.return_checks.is_empty());
}

// test_endpoint_restore_durable.ReturnTest.test_other_endpoint_identifier_key_and_incomplete_do_not_write
#[test]
fn return_other_endpoint_identifier_key_and_incomplete_do_not_write() {
    for mismatch in ["endpoint", "identifier", "key", "incomplete", "missing"] {
        let (mut e, data) = prepare(false);
        back(&data);
        {
            let mut d = lock(&data);
            match mismatch {
                "endpoint" => {
                    d.endpoint = "dev-c".to_owned();
                    d.sessions.push((
                        "b:other-device".to_owned(),
                        Rec {
                            key: "b".to_owned(),
                            muted: true,
                            volume: 0.6,
                            endpoint: "dev-c".to_owned(),
                        },
                    ));
                }
                "identifier" => d.id_prefix = Some("other:".to_owned()),
                "key" => {
                    d.rec("b:1").unwrap().key = "other".to_owned();
                    d.remove("system:1");
                }
                "incomplete" => d.incomplete = true,
                _ => {
                    d.remove("b:1");
                    d.remove("system:1");
                }
            }
        }
        clear_writes(&data);
        e.capture().unwrap();
        assert!(!any_write(&data), "{mismatch}");
        assert!(!e.return_checks.is_empty(), "{mismatch}");
    }
}

// test_endpoint_restore_durable.ReturnTest.test_failure_and_unknown_are_not_success_and_not_retried
#[test]
fn return_failure_and_unknown_are_not_success_and_not_retried() {
    for failure in ["reject", "raise-after", "read"] {
        let (mut e, data) = prepare(false);
        back(&data);
        {
            let mut d = lock(&data);
            for t in ["b:1", "system:1"] {
                let set = match failure {
                    "reject" => &mut d.fail,
                    "raise-after" => &mut d.raise_after,
                    _ => &mut d.read_fail,
                };
                set.insert(t.to_owned());
            }
        }
        e.take_log();
        e.capture().unwrap();
        assert!(e.restore_note.contains("確認できません"), "{failure}");
        assert!(logged(&mut e, "ok=false"), "{failure}");
        clear_writes(&data);
        e.capture().unwrap();
        assert!(!any_write(&data), "{failure}");
        assert!(e.return_checks.is_empty(), "{failure}");
    }
}

// test_endpoint_restore_durable.ReturnTest.test_same_endpoint_restore_has_no_return_plan
#[test]
fn return_same_endpoint_restore_has_no_return_plan() {
    let (mut e, data) = durable(false);
    super::solo(&mut e, &data, "a").unwrap();
    e.restore().unwrap();
    assert!(e.return_checks.is_empty());
}

// test_endpoint_restore_durable.ReturnTest.test_empty_identifier_does_not_authorize_return
#[test]
fn return_empty_identifier_does_not_authorize_return() {
    let (mut e, data) = engine(); // 系統が空の偽物
    super::solo(&mut e, &data, "a").unwrap();
    lock(&data).endpoint = "dev-b".to_owned();
    e.restore().unwrap();
    assert!(e.return_checks.is_empty());
}

// test_endpoint_restore_durable.ReturnTest.test_pending_contains_values_and_ends_with_engine_lifetime
#[test]
fn return_pending_contains_values_and_ends_with_engine_lifetime() {
    let (e, data) = prepare(false);
    let keys: HashSet<_> = e.return_checks.keys().cloned().collect();
    assert_eq!(keys, HashSet::from([identity("b"), identity("system")]));
    let fresh = AudioEngine::new(Box::new(TestBackend(data)));
    assert!(fresh.return_checks.is_empty());
}

// test_endpoint_restore_durable.ReturnTest.test_failed_old_restore_does_not_schedule
#[test]
fn return_failed_old_restore_does_not_schedule() {
    let (mut e, data) = durable(false);
    super::solo(&mut e, &data, "a").unwrap();
    {
        let mut d = lock(&data);
        d.endpoint = "dev-b".to_owned();
        d.fail.insert("b:1".to_owned());
        d.fail.insert("system:1".to_owned());
    }
    assert_eq!(e.restore(), Ok(false));
    assert!(e.return_checks.is_empty());
    assert!(!e.undo.is_empty());
}

// test_endpoint_restore_durable.ReturnTest.test_unconfirmed_solo_write_does_not_authorize_return
#[test]
fn return_unconfirmed_solo_write_does_not_authorize_return() {
    let (mut e, data) = durable(false);
    super::solo(&mut e, &data, "a").unwrap();
    for u in e.undo.values_mut() {
        u.confirmed = false;
    }
    lock(&data).endpoint = "dev-b".to_owned();
    e.restore().unwrap();
    assert!(e.return_checks.is_empty());
}

// test_endpoint_restore_durable.ReturnTest.test_multiple_sessions_are_checked_once_together
#[test]
fn return_multiple_sessions_are_checked_once_together() {
    let (mut e, data) = durable(false);
    lock(&data).add("b:2", "b", 0.6);
    super::solo(&mut e, &data, "a").unwrap();
    lock(&data).endpoint = "dev-b".to_owned();
    e.restore().unwrap();
    back(&data);
    clear_writes(&data);
    e.capture().unwrap();
    let mut done: Vec<String> = lock(&data).order.iter().map(|(_, v)| v.clone()).collect();
    done.sort();
    assert_eq!(done, ["b:1 false", "b:2 false", "system:1 false"]);
    assert!(e.return_checks.is_empty());
}

// test_endpoint_restore_durable.ReturnTest.test_new_solo_on_other_device_cancels_only_its_targets
#[test]
fn return_new_solo_on_other_device_cancels_only_its_targets() {
    let (mut e, data) = prepare(false);
    {
        let mut d = lock(&data);
        for (token, key) in [("a:1:new", "a"), ("b:1:new", "b")] {
            d.sessions.push((
                token.to_owned(),
                Rec {
                    key: key.to_owned(),
                    muted: false,
                    volume: 0.5,
                    endpoint: "dev-b".to_owned(),
                },
            ));
        }
    }
    let _ = e.execute(&request(&data, Op::Solo, "a"));
    let keys: HashSet<_> = e.return_checks.keys().cloned().collect();
    assert_eq!(keys, HashSet::from([identity("system")]));
}

// test_endpoint_restore_durable.ReturnTest.test_missing_session_can_appear_later
#[test]
fn return_missing_session_can_appear_later() {
    let (mut e, data) = prepare(false);
    back(&data);
    let saved = lock(&data).rec("b:1").unwrap().clone();
    lock(&data).remove("b:1");
    e.capture().unwrap();
    assert!(e.return_checks.keys().any(|(_, k, _)| k == "b"));
    lock(&data).sessions.push(("b:1".to_owned(), saved));
    e.capture().unwrap();
    assert!(!muted(&data, "b:1"));
}

// test_endpoint_restore_durable.ReturnTest.test_mute_elsewhere_does_not_cancel_other_keys
#[test]
fn return_mute_elsewhere_does_not_cancel_other_keys() {
    let (mut e, data) = prepare(false);
    lock(&data).sessions.push((
        "other:1".to_owned(),
        Rec {
            key: "other".to_owned(),
            muted: false,
            volume: 0.4,
            endpoint: "dev-b".to_owned(),
        },
    ));
    let _ = e.execute(&request(&data, Op::Mute(true), "other"));
    assert_eq!(e.return_checks.len(), 2);
}

// test_endpoint_restore_durable.ReturnTest.test_hold_model_releasing_reference_changes_visible_mute
#[test]
fn return_hold_model_releasing_reference_changes_visible_mute() {
    let (mut e, data) = prepare(true);
    e.capture().unwrap(); // 解除の後の取得: 捨てる機会の1回目だけ
    back(&data);
    let mut b = TestBackend(Arc::clone(&data));
    let b_muted = |b: &mut TestBackend| {
        b.capture()
            .unwrap()
            .sessions
            .into_iter()
            .find(|s| s.key == "b")
            .unwrap()
            .muted
    };
    assert!(b_muted(&mut b));
    b.release_unused(&HashSet::new());
    assert!(!b_muted(&mut b));
}

// test_endpoint_restore_durable.ReturnTest.test_return_notice_survives_another_family_warning
#[test]
fn return_notice_survives_another_family_warning() {
    let (mut e, data) = prepare(false);
    e.families.push(RestoreFamily {
        key: "other".to_owned(),
        endpoint: "dev-a".to_owned(),
        identifier: "other-id".to_owned(),
        generation: 0,
        name: "Other".to_owned(),
        roots: BTreeSet::new(),
        initial: HashSet::new(),
        blocked: "unknown".to_owned(),
        released: false,
        departed: false,
        fulfilled: false,
        claimed: BTreeSet::new(),
        excluded: HashSet::new(),
    });
    back(&data);
    e.capture().unwrap();
    assert!(
        e.restore_note.contains("出力先が戻ったので"),
        "{}",
        e.restore_note
    );
    assert!(
        e.restore_note.contains("自動で戻せません"),
        "{}",
        e.restore_note
    );
}

// test_endpoint_restore_durable.ReturnTest.test_write_accepted_but_still_muted_is_not_success
#[test]
fn return_write_accepted_but_still_muted_is_not_success() {
    let (mut e, data) = prepare(false);
    back(&data);
    lock(&data).mute_does_not_stick = true; // 受け付けたと返すが、値は変わらない
    e.take_log();
    e.capture().unwrap();
    assert!(writes(&data, "b:1", false) > 1);
    assert!(muted(&data, "b:1"));
    let log = e.take_log();
    assert!(
        log.iter()
            .any(|l| l.contains("app=b observed=muted") && l.contains("ok=false"))
    );
    assert!(e.restore_note.contains("確認できません"));
    assert!(!e.restore_note.contains("戻しました"));
}

// test_endpoint_restore_durable.ReturnTest.test_one_failure_is_not_hidden_by_later_success
#[test]
fn return_one_failure_is_not_hidden_by_later_success() {
    let (mut e, data) = prepare(false);
    back(&data);
    lock(&data).fail.insert("b:1".to_owned()); // b は失敗、あとに続くシステム音は成功
    e.capture().unwrap();
    assert!(!muted(&data, "system:1"));
    assert!(e.restore_note.contains("確認できません"));
    assert!(!e.restore_note.contains("戻しました"));
}

// test_endpoint_restore_durable.ReturnTest.test_volume_on_other_device_keeps_return_plan
#[test]
fn return_volume_on_other_device_keeps_return_plan() {
    let (mut e, data) = prepare(false);
    {
        let mut d = lock(&data);
        for (token, key) in [("a:b", "a"), ("b:b", "b")] {
            d.sessions.push((
                token.to_owned(),
                Rec {
                    key: key.to_owned(),
                    muted: false,
                    volume: 0.5,
                    endpoint: "dev-b".to_owned(),
                },
            ));
        }
    }
    assert_eq!(e.execute(&request(&data, Op::Volume(0.3), "a")), Ok(true));
    assert!(e.return_checks.contains_key(&identity("b")));
    back(&data);
    e.capture().unwrap();
    assert!(!muted(&data, "b:1"));
}

// ---- BackgroundTest・ReturnNoteTest(本物のワーカーと背景の取り直し)----

fn durable_harness(held: bool) -> Harness {
    let h = Harness::new();
    {
        let mut d = lock(&h.data);
        d.durable = true;
        d.durable_held = held;
        d.id_prefix = Some("session:".to_owned());
    }
    h
}

// test_endpoint_restore_durable.BackgroundTest.test_closed_pane_round_trip_held_and_forgotten
#[test]
fn background_closed_pane_round_trip_held_and_forgotten() {
    for held in [true, false] {
        let mut c = Closed::new(durable_harness(held));
        let id = c.h.s.request(Op::Solo, "a");
        c.done(id);
        lock(&c.h.data).endpoint = "dev-b".to_owned();
        assert!(c.until(|c| c.h.s.solo_key().is_none()), "held={held}");
        assert!(c.h.s.solo().monitoring);
        if held {
            assert!(c.until(|c| lock(&c.h.data).durable_hidden.is_empty()));
        }
        lock(&c.h.data).endpoint = "dev-a".to_owned();
        assert!(
            c.until(|c| !muted(&c.h.data, "b:1") && !muted(&c.h.data, "system:1")),
            "held={held}"
        );
        assert!(c.until(|c| !c.h.s.solo().monitoring), "held={held}");
        assert!(!c.pane.is_visible());
        assert!(muted(&c.h.data, "c:1"));
        if !held {
            assert!(
                c.pane.status.contains("出力先が戻ったので"),
                "{}",
                c.pane.status
            );
        }
    }
}

/// ソロ → 別の出力先で自動の解除 → 元の出力先へ戻って、予定が終わるまで(ReturnNoteTest の round_trip)。
fn round_trip(p: &mut PaneHarness) {
    let id = p.h.s.request(Op::Solo, "a");
    assert!(p.until(|p| p.h.has(id, CommandStatus::Done)));
    lock(&p.h.data).endpoint = "dev-b".to_owned();
    assert!(p.until(|p| p.h.s.solo_key().is_none()));
    lock(&p.h.data).endpoint = "dev-a".to_owned();
    assert!(p.until(|p| !p.h.s.solo().monitoring));
}

/// 閉じた状態から始める(Python 版の ReturnNoteTest はペインを作るだけで開かない)。
fn closed_pane_harness() -> PaneHarness {
    let mut p = PaneHarness::with(durable_harness(false));
    p.close();
    p
}

// test_endpoint_restore_durable.ReturnNoteTest.test_success_note_once
#[test]
fn return_note_success_note_once() {
    let mut p = closed_pane_harness();
    round_trip(&mut p);
    p.reopen();
    assert!(p.until(|p| p.pane.status.contains(RETURN_NOTE)));
    p.close();
    p.reopen();
    p.advance(300);
    assert!(!p.pane.status.contains(RETURN_NOTE), "{}", p.pane.status);
    assert!(p.h.s.solo().restore_note.contains(RETURN_NOTE)); // ワーカーには残っている
    // 次の往復でまた戻したら、また見せる(M で一度消えるのはワーカーの決まり)
    p.close();
    let id = p.h.s.request(Op::Mute(true), "c");
    assert!(p.until(|p| p.h.has(id, CommandStatus::Done)));
    assert!(!p.h.s.solo().restore_note.contains(RETURN_NOTE));
    round_trip(&mut p);
    p.reopen();
    assert!(p.until(|p| p.pane.status.contains(RETURN_NOTE)));
}

// test_endpoint_restore_durable.ReturnNoteTest.test_failure_note_stays
#[test]
fn return_note_failure_note_stays() {
    let mut p = closed_pane_harness();
    let id = p.h.s.request(Op::Solo, "a");
    assert!(p.until(|p| p.h.has(id, CommandStatus::Done)));
    lock(&p.h.data).endpoint = "dev-b".to_owned();
    assert!(p.until(|p| p.h.s.solo_key().is_none()));
    lock(&p.h.data).fail.insert("b:1".to_owned());
    lock(&p.h.data).endpoint = "dev-a".to_owned();
    assert!(p.until(|p| p.h.s.solo().restore_note.contains("確認できません")));
    p.reopen();
    assert!(p.until(|p| p.pane.status.contains("確認できません")));
    p.close();
    p.reopen();
    p.advance(300);
    assert!(p.pane.status.contains("確認できません"));
}
