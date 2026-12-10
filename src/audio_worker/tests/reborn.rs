//! Python 版 `tests/test_solo_reborn.py` の RebornTest のうち、タブの例外に関係しない分(段階2c)。
//! タブの例外(`tab-mute`・`tab-ready`)の分は段階2e、終了の警告を GUI へ届ける分は段階2f で移す。
//!
//! Python 版の RebornBackend: b はブラウザ(exe のフルパスの key)で、系統(SessionIdentifier)を持つ。
//! `reborn()` は「b が再起動して、新しい token のセッションになった」形。

use super::*;

const BROWSER: &str = r"c:\apps\helium\chrome.exe";
const SID: &str = "browser-session";

fn setup() -> (AudioEngine, Arc<Mutex<Data>>) {
    let (e, data) = engine();
    {
        let mut d = lock(&data);
        d.rec("b:1").unwrap().key = BROWSER.to_owned();
        d.identifiers.insert("b:1".to_owned(), SID.to_owned());
    }
    (e, data)
}

/// b が再起動した形(Python 版の `reborn`)。
struct Reborn<'a> {
    token: &'a str,
    muted: bool,
    endpoint: &'a str,
    identifier: &'a str,
    remove: bool,
}

const REBORN: Reborn<'static> = Reborn {
    token: "b:2",
    muted: true,
    endpoint: "dev-a",
    identifier: SID,
    remove: true,
};

fn reborn(data: &Arc<Mutex<Data>>, r: Reborn) {
    let mut d = lock(data);
    if r.remove {
        d.remove("b:1");
    }
    d.sessions.push((
        r.token.to_owned(),
        Rec {
            key: BROWSER.to_owned(),
            muted: r.muted,
            volume: 0.6,
            endpoint: r.endpoint.to_owned(),
        },
    ));
    d.identifiers
        .insert(r.token.to_owned(), r.identifier.to_owned());
}

fn solo(e: &mut AudioEngine, data: &Arc<Mutex<Data>>, key: &str) {
    assert_eq!(super::solo(e, data, key), Ok(true));
}

fn off(e: &mut AudioEngine) -> Result<bool, ExecError> {
    e.execute(&request_no_capture(Op::Unsolo))
}

fn muted(data: &Arc<Mutex<Data>>, token: &str) -> bool {
    lock(data).rec(token).unwrap().muted
}

/// その token へ、その値を書こうとした回数(失敗した書き込みも数える。Python 版の `writes.count`)。
fn writes(data: &Arc<Mutex<Data>>, token: &str, value: bool) -> usize {
    let want = format!("{token} {value}");
    lock(data)
        .order
        .iter()
        .filter(|(k, v)| *k == "mute" && *v == want)
        .count()
}

fn del(data: &Arc<Mutex<Data>>, token: &str) {
    lock(data).remove(token);
}

// test_solo_reborn.RebornTest.test_reborn_restores_without_poll
#[test]
fn reborn_restores_without_poll() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    assert_eq!(off(&mut e), Ok(true));
    assert!(!muted(&data, "b:2"));
    assert_eq!(writes(&data, "b:2", false), 1);
}

// test_solo_reborn.RebornTest.test_late_session_after_unsolo
#[test]
fn reborn_late_session_after_unsolo() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    del(&data, "b:1");
    assert_eq!(off(&mut e), Ok(true));
    reborn(&data, REBORN);
    e.capture().unwrap();
    assert!(!muted(&data, "b:2"));
    assert_eq!(writes(&data, "b:2", false), 1);
}

// test_solo_reborn.RebornTest.test_automatic_restore_returns_unmuted_frame_immediately
#[test]
fn reborn_automatic_restore_returns_unmuted_frame_immediately() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    del(&data, "b:1");
    assert_eq!(off(&mut e), Ok(true));
    reborn(&data, REBORN);
    let frame = e.capture().unwrap(); // 後の取得で直ることではなく、この戻り値を確かめる
    assert!(!muted(&data, "b:2"));
    let sessions: Vec<_> = frame.sessions.iter().filter(|s| s.token == "b:2").collect();
    let apps: Vec<_> = frame.apps.iter().filter(|a| a.key == BROWSER).collect();
    assert_eq!(sessions.len(), 1);
    assert_eq!(apps.len(), 1);
    assert!(!sessions[0].muted);
    assert!(!apps[0].muted);
}

// test_solo_reborn.RebornTest.test_inheritance_never_writes_until_unsolo
#[test]
fn reborn_inheritance_never_writes_until_unsolo() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    let before = lock(&data).order.clone();
    e.capture().unwrap();
    assert_eq!(lock(&data).order, before);
    assert!(e.undo.contains_key("b:2"));
    assert!(e.restore_note.contains("解除時"), "{}", e.restore_note);
    assert_eq!(off(&mut e), Ok(true));
}

// test_solo_reborn.RebornTest.test_multiple_and_staggered_successors
#[test]
fn reborn_multiple_and_staggered_successors() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    reborn(
        &data,
        Reborn {
            token: "b:3",
            remove: false,
            ..REBORN
        },
    );
    assert_eq!(off(&mut e), Ok(true));
    reborn(
        &data,
        Reborn {
            token: "b:4",
            remove: false,
            ..REBORN
        },
    );
    for _ in 0..3 {
        e.capture().unwrap();
    }
    for token in ["b:2", "b:3", "b:4"] {
        assert!(!muted(&data, token), "{token}");
        assert_eq!(writes(&data, token, false), 1, "{token}");
    }
}

// test_solo_reborn.RebornTest.test_two_restarts_keep_original
#[test]
fn reborn_two_restarts_keep_original() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    e.capture().unwrap();
    del(&data, "b:2");
    reborn(
        &data,
        Reborn {
            token: "b:3",
            ..REBORN
        },
    );
    e.capture().unwrap();
    assert_eq!(off(&mut e), Ok(true));
    assert!(!muted(&data, "b:3"));
}

// test_solo_reborn.RebornTest.test_unmuted_successor_is_never_claimed_later
#[test]
fn reborn_unmuted_successor_is_never_claimed_later() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(
        &data,
        Reborn {
            muted: false,
            ..REBORN
        },
    );
    e.capture().unwrap();
    lock(&data).rec("b:2").unwrap().muted = true;
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
    assert_eq!(writes(&data, "b:2", false), 0);
}

// test_solo_reborn.RebornTest.test_originally_muted_and_weak_keys_are_not_inherited
#[test]
fn reborn_originally_muted_and_weak_keys_are_not_inherited() {
    for (key, was_muted) in [
        (BROWSER, true),
        ("name:chrome.exe", false),
        ("pid:123", false),
        ("system", false),
    ] {
        let (mut e, data) = setup();
        {
            let mut d = lock(&data);
            let r = d.rec("b:1").unwrap();
            r.key = key.to_owned();
            r.muted = was_muted;
        }
        solo(&mut e, &data, "a");
        reborn(&data, REBORN);
        lock(&data).rec("b:2").unwrap().key = key.to_owned();
        assert_eq!(off(&mut e), Ok(true), "{key}");
        assert!(muted(&data, "b:2"), "{key}");
    }
}

// test_solo_reborn.RebornTest.test_solo_target_unmute_is_not_transferred
#[test]
fn reborn_solo_target_unmute_is_not_transferred() {
    let (mut e, data) = setup();
    lock(&data).rec("b:1").unwrap().muted = true;
    solo(&mut e, &data, BROWSER);
    reborn(
        &data,
        Reborn {
            muted: false,
            ..REBORN
        },
    );
    assert_eq!(off(&mut e), Ok(true));
    assert!(!muted(&data, "b:2"));
    assert_eq!(writes(&data, "b:2", true), 0);
}

// test_solo_reborn.RebornTest.test_identity_mismatch
#[test]
fn reborn_identity_mismatch() {
    for change in ["key", "identifier", "missing-identifier", "endpoint"] {
        let (mut e, data) = setup();
        solo(&mut e, &data, "a");
        reborn(
            &data,
            Reborn {
                identifier: if change == "identifier" { "other" } else { SID },
                endpoint: if change == "endpoint" {
                    "dev-b"
                } else {
                    "dev-a"
                },
                ..REBORN
            },
        );
        {
            let mut d = lock(&data);
            if change == "key" {
                d.rec("b:2").unwrap().key = r"c:\other\chrome.exe".to_owned();
            }
            if change == "missing-identifier" {
                d.identifiers.insert("b:2".to_owned(), String::new());
            }
        }
        e.capture().unwrap();
        assert!(!e.undo.contains_key("b:2"), "{change}");
        assert_eq!(off(&mut e), Ok(true), "{change}");
        assert!(muted(&data, "b:2"), "{change}");
        assert_eq!(writes(&data, "b:2", false), 0, "{change}");
    }
}

// test_solo_reborn.RebornTest.test_old_endpoint_return
#[test]
fn reborn_old_endpoint_return() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    lock(&data).endpoint = "dev-b".to_owned();
    reborn(&data, REBORN);
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
    lock(&data).endpoint = "dev-a".to_owned();
    e.capture().unwrap();
    assert!(!muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_different_default_endpoint_not_inherited
#[test]
fn reborn_different_default_endpoint_not_inherited() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    lock(&data).endpoint = "dev-b".to_owned();
    reborn(
        &data,
        Reborn {
            endpoint: "dev-b",
            ..REBORN
        },
    );
    e.capture().unwrap();
    assert!(!e.undo.contains_key("b:2"));
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_incomplete_poll_does_not_claim
#[test]
fn reborn_incomplete_poll_does_not_claim() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    lock(&data).incomplete = true;
    e.capture().unwrap();
    assert!(!e.undo.contains_key("b:2"));
}

// test_solo_reborn.RebornTest.test_never_claim_initially_unmuted_token
#[test]
fn reborn_never_claim_initially_unmuted_token() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(
        &data,
        Reborn {
            muted: false,
            ..REBORN
        },
    );
    e.capture().unwrap();
    assert!(!e.undo.contains_key("b:2"));
    assert_eq!(writes(&data, "b:2", true), 0);
}

// test_solo_reborn.RebornTest.test_seen_unmuted_before_disappearance_is_excluded
#[test]
fn reborn_seen_unmuted_before_disappearance_is_excluded() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(
        &data,
        Reborn {
            muted: false,
            remove: false,
            ..REBORN
        },
    );
    lock(&data).incomplete = true;
    e.capture().unwrap();
    {
        let mut d = lock(&data);
        d.incomplete = false;
        d.rec("b:2").unwrap().muted = true;
        d.remove("b:1");
    }
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_live_old_session_and_temporary_overlap
#[test]
fn reborn_live_old_session_and_temporary_overlap() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(
        &data,
        Reborn {
            remove: false,
            ..REBORN
        },
    );
    e.capture().unwrap();
    assert!(!e.undo.contains_key("b:2"));
    assert!(lock(&data).last_owned.contains("b:1"));
    del(&data, "b:1");
    e.capture().unwrap();
    assert!(e.undo.contains_key("b:2"));
    assert_eq!(off(&mut e), Ok(true));
    assert!(!muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_partial_enumeration_keeps_ownership
#[test]
fn reborn_partial_enumeration_keeps_ownership() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    lock(&data).incomplete = true;
    assert_eq!(off(&mut e), Ok(false));
    assert!(e.undo.contains_key("b:1"));
    assert!(!e.undo.contains_key("b:2"));
    lock(&data).incomplete = false;
    assert_eq!(off(&mut e), Ok(true));
    assert!(!muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_hidden_old_and_unknown_read_are_not_disappearance
#[test]
fn reborn_hidden_old_and_unknown_read_are_not_disappearance() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(
        &data,
        Reborn {
            remove: false,
            ..REBORN
        },
    );
    lock(&data).hidden.insert("b:1".to_owned());
    e.capture().unwrap();
    assert!(!e.undo.contains_key("b:2"));
    lock(&data).read_fail.insert("b:1".to_owned());
    e.capture().unwrap();
    assert!(!e.undo.contains_key("b:2"));
    assert_eq!(off(&mut e), Ok(false));
    assert!(e.undo.contains_key("b:1"));
}

// test_solo_reborn.RebornTest.test_initial_write_unknown_never_authorizes_inheritance
#[test]
fn reborn_initial_write_unknown_never_authorizes_inheritance() {
    let (mut e, data) = setup();
    lock(&data).read_fail.insert("b:1".to_owned());
    assert_eq!(super::solo(&mut e, &data, "a"), Ok(false));
    lock(&data).read_fail.clear();
    reborn(&data, REBORN);
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_mixed_initial_ownership_is_ambiguous
#[test]
fn reborn_mixed_initial_ownership_is_ambiguous() {
    let (mut e, data) = setup();
    reborn(
        &data,
        Reborn {
            token: "b:0",
            remove: false,
            ..REBORN
        },
    );
    solo(&mut e, &data, "a");
    del(&data, "b:0");
    reborn(&data, REBORN);
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
    assert!(
        e.restore_note.contains("自動で戻せません"),
        "{}",
        e.restore_note
    );
}

// test_solo_reborn.RebornTest.test_external_unmute_cancels_future_inheritance
#[test]
fn reborn_external_unmute_cancels_future_inheritance() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    lock(&data).rec("b:1").unwrap().muted = false;
    e.capture().unwrap();
    reborn(&data, REBORN);
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_external_unmute_of_inherited_token_cancels_family
#[test]
fn reborn_external_unmute_of_inherited_token_cancels_family() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    e.capture().unwrap();
    lock(&data).rec("b:2").unwrap().muted = false;
    assert_eq!(off(&mut e), Ok(true));
    reborn(
        &data,
        Reborn {
            token: "b:3",
            remove: false,
            ..REBORN
        },
    );
    e.capture().unwrap();
    assert!(muted(&data, "b:3"));
}

// test_solo_reborn.RebornTest.test_missing_session_identifier_reports_ambiguity
#[test]
fn reborn_missing_session_identifier_reports_ambiguity() {
    let (mut e, data) = setup();
    lock(&data)
        .identifiers
        .insert("b:1".to_owned(), String::new());
    solo(&mut e, &data, "a");
    reborn(
        &data,
        Reborn {
            identifier: "",
            ..REBORN
        },
    );
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
    assert!(
        e.restore_note.contains("自動で戻せません"),
        "{}",
        e.restore_note
    );
}

// test_solo_reborn.RebornTest.test_manual_mute_cancels_family_but_volume_does_not
#[test]
fn reborn_manual_mute_cancels_family_but_volume_does_not() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    e.capture().unwrap();
    assert_eq!(
        e.execute(&request(&data, Op::Volume(0.4), BROWSER)),
        Ok(true)
    );
    assert!(e.undo.contains_key("b:2"));
    assert_eq!(
        e.execute(&request(&data, Op::Mute(true), BROWSER)),
        Ok(true)
    );
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_same_value_manual_mute_is_restored_by_decision
#[test]
fn reborn_same_value_manual_mute_is_restored_by_decision() {
    // Windows が覚えていた値か、取得の前に手でミュートしたかは見分けられない。戻す側に決めた。
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    assert_eq!(off(&mut e), Ok(true));
    assert!(!muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_partial_restore_failure_and_no_poll_retry
#[test]
fn reborn_partial_restore_failure_and_no_poll_retry() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    reborn(
        &data,
        Reborn {
            token: "b:3",
            remove: false,
            ..REBORN
        },
    );
    lock(&data).fail.insert("b:3".to_owned());
    assert_eq!(off(&mut e), Ok(false));
    let count = writes(&data, "b:3", false);
    for _ in 0..3 {
        e.capture().unwrap();
    }
    assert_eq!(writes(&data, "b:3", false), count);
    assert!(!muted(&data, "b:2"));
    assert!(e.undo.contains_key("b:3"));
    lock(&data).fail.clear();
    assert_eq!(off(&mut e), Ok(true));
}

// test_solo_reborn.RebornTest.test_write_then_exception_is_read_confirmed_without_resend
#[test]
fn reborn_write_then_exception_is_read_confirmed_without_resend() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    lock(&data).raise_after.insert("b:2".to_owned());
    assert_eq!(off(&mut e), Ok(false));
    e.capture().unwrap();
    assert!(!e.undo.contains_key("b:2"));
    assert_eq!(writes(&data, "b:2", false), 1);
}

// test_solo_reborn.RebornTest.test_pending_does_not_block_next_solo_and_new_ownership_wins
#[test]
fn reborn_pending_does_not_block_next_solo_and_new_ownership_wins() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    del(&data, "b:1");
    assert_eq!(off(&mut e), Ok(true));
    solo(&mut e, &data, "c"); // 来ていない予定があっても断らない
    reborn(
        &data,
        Reborn {
            muted: false,
            ..REBORN
        },
    );
    e.capture().unwrap(); // 古い予定は、解除の状態を持たない
    solo(&mut e, &data, "a"); // 新しいソロが、この token を実際にミュートする
    assert!(muted(&data, "b:2"));
    assert!(
        e.restore_note.contains("自動で戻せません"),
        "{}",
        e.restore_note
    );
    assert_eq!(e.undo["b:2"].generation, e.generation);
    assert_eq!(off(&mut e), Ok(true));
    assert!(!muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_pending_shutdown_succeeds_with_warning
#[test]
fn reborn_pending_shutdown_succeeds_with_warning() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    del(&data, "b:1");
    assert_eq!(e.execute(&request_no_capture(Op::Shutdown)), Ok(true));
    let warning = e.shutdown_warning();
    assert!(warning.contains("ミュートが残る"), "{warning}");
    assert!(warning.contains('M'), "{warning}");
    assert_eq!(e.solo_key, None);
}

// test_solo_reborn.RebornTest.test_pending_only_shutdown_even_if_enumeration_fails
#[test]
fn reborn_pending_only_shutdown_even_if_enumeration_fails() {
    for failure in ["partial", "exception"] {
        let (mut e, data) = setup();
        solo(&mut e, &data, "a");
        del(&data, "b:1");
        assert_eq!(off(&mut e), Ok(true));
        {
            let mut d = lock(&data);
            d.incomplete = failure == "partial";
            d.capture_error = failure == "exception";
        }
        assert_eq!(
            e.execute(&request_no_capture(Op::Shutdown)),
            Ok(true),
            "{failure}"
        );
        assert!(e.shutdown_warning().contains("ミュートが残る"), "{failure}");
    }
}

// test_solo_reborn.RebornTest.test_no_new_session_is_muted
#[test]
fn reborn_no_new_session_is_muted() {
    let (mut e, data) = setup();
    let req = request(&data, Op::Solo, "a");
    reborn(
        &data,
        Reborn {
            muted: false,
            remove: false,
            ..REBORN
        },
    );
    assert_eq!(e.execute(&req), Ok(true));
    assert!(!muted(&data, "b:2"));
    assert_eq!(writes(&data, "b:2", true), 0);
}

// ---- RebornServiceTest(本物のワーカー。背景の取り直しで戻す)----

// test_solo_reborn.RebornServiceTest.test_hidden_pane_background_restores_and_shows_note
#[test]
fn reborn_service_hidden_pane_background_restores_and_shows_note() {
    let mut h = Harness::new();
    {
        let mut d = lock(&h.data);
        d.rec("b:1").unwrap().key = BROWSER.to_owned();
        d.identifiers.insert("b:1".to_owned(), SID.to_owned());
    }
    h.s.poll(PollKind::State);
    assert!(h.until(|h| h.s.polls.is_empty() && h.s.apps().iter().any(|a| a.key == BROWSER)));
    let mut pane = crate::pane::Pane::new(); // 開かない
    let id = h.s.request(Op::Solo, "a");
    assert!(h.until(|h| h.has(id, CommandStatus::Done)));
    del(&h.data, "b:1");
    let id = h.s.request(Op::Unsolo, "");
    assert!(h.until(|h| h.has(id, CommandStatus::Done)));
    pane.audio_changed(&mut h.s);
    assert!(pane.status.contains("現れたら"), "{}", pane.status);
    reborn(&h.data, REBORN);
    // 本物の背景の取り直しを待つ(GUI からは取得を頼まない)。
    let deadline = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < deadline
        && !(!muted(&h.data, "b:2") && h.s.solo().restore_note.contains("戻しました"))
    {
        h.s.tick_background(Instant::now());
        h.pump();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!muted(&h.data, "b:2"));
    assert!(h.s.solo().restore_note.contains("戻しました"));
    assert!(!pane.is_visible());
    pane.audio_changed(&mut h.s);
    assert!(pane.status.contains("戻しました"), "{}", pane.status);
    // COM(の代わり)は全部ワーカーのスレッドで呼んだ
    let d = lock(&h.data);
    assert!(d.calls.iter().all(|(_, t)| Some(*t) == d.created));
}

// ---- Python に無い確かめ(段階2c で書いた判断)----

#[test]
fn reborn_background_poll_runs_only_while_monitoring() {
    let mut h = Harness::new();
    let start = Instant::now();
    let captures = |h: &Harness| {
        lock(&h.data)
            .calls
            .iter()
            .filter(|(c, _)| *c == "capture")
            .count()
    };
    // ソロも予定も無ければ、背景では取り直さない
    let before = captures(&h);
    h.s.tick_background(start);
    h.s.tick_background(start + BACKGROUND_POLL * 3);
    assert!(h.s.polls.is_empty());
    assert_eq!(captures(&h), before);
    let id = h.s.request(Op::Solo, "a");
    assert!(h.until(|h| h.has(id, CommandStatus::Done)));
    assert!(h.s.solo().monitoring);
    assert!(
        h.events
            .contains(&AudioEvent::Log("audio background poll: on".to_owned()))
    );
    let t = Instant::now();
    h.s.tick_background(t); // 最初は時刻を決めるだけ
    assert!(h.s.polls.is_empty());
    h.s.tick_background(t + BACKGROUND_POLL);
    assert!(h.s.polls.contains(&PollKind::State));
}

#[test]
fn reborn_is_abs_path_accepts_only_full_paths() {
    assert!(is_abs_path(r"c:\apps\helium\chrome.exe"));
    assert!(is_abs_path(r"\\server\share\app.exe"));
    for weak in [
        "name:chrome.exe",
        "pid:123",
        "system",
        "c:",
        "chrome.exe",
        "",
    ] {
        assert!(!is_abs_path(weak), "{weak}");
    }
}

#[test]
fn reborn_solo_on_incomplete_enumeration_is_ambiguous() {
    // ソロを始めたときの列挙が欠けていたら、最初の所有がはっきりしない: 自動では引き継がない。
    let (mut e, data) = setup();
    lock(&data).incomplete = true;
    solo(&mut e, &data, "a");
    lock(&data).incomplete = false;
    reborn(&data, REBORN);
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
    assert!(
        e.restore_note.contains("自動で戻せません"),
        "{}",
        e.restore_note
    );
}

#[test]
fn reborn_new_solo_drops_fulfilled_plan() {
    // 戻し終えた予定は、次のソロで捨てる(前の「戻しました」を新しいソロに持ち越さない)。
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    assert_eq!(off(&mut e), Ok(true));
    e.capture().unwrap();
    assert!(e.restore_note.contains("戻しました"), "{}", e.restore_note);
    solo(&mut e, &data, "c");
    assert!(!e.restore_note.contains("戻しました"), "{}", e.restore_note);
    assert!(e.families.iter().all(|f| f.generation == e.generation));
}

#[test]
fn reborn_manual_mute_ends_plan_and_failed_mute_still_blocks() {
    // 手で M を押せたら、そのアプリの予定は終わり(知らせも残さない)。
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    e.capture().unwrap();
    assert_eq!(
        e.execute(&request(&data, Op::Mute(true), BROWSER)),
        Ok(true)
    );
    assert!(e.families.is_empty());
    assert_eq!(off(&mut e), Ok(true));
    assert!(!e.restore_note.contains("自動で"), "{}", e.restore_note);
    // M が書けなくても、押した意図は残る: 引き継いだものを自動では戻さない。
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    reborn(&data, REBORN);
    e.capture().unwrap();
    lock(&data).fail.insert("b:2".to_owned());
    assert_eq!(
        e.execute(&request(&data, Op::Mute(false), BROWSER)),
        Ok(false)
    );
    lock(&data).fail.clear();
    let _ = off(&mut e);
    assert!(muted(&data, "b:2"));
    assert_eq!(writes(&data, "b:2", false), 1); // 手で押した1回だけ(自動では書かない)
}

// ---- 段階2e: RebornTest のタブの例外の分 ----

fn tab(
    e: &mut AudioEngine,
    data: &Arc<Mutex<Data>>,
    muted: bool,
    generation: Option<u64>,
) -> Result<bool, ExecError> {
    let generation = generation.unwrap_or(e.generation);
    e.execute(&request(data, Op::TabMute { generation, muted }, BROWSER))
}

fn tab_ready(
    e: &mut AudioEngine,
    data: &Arc<Mutex<Data>>,
    generation: u64,
) -> Result<bool, ExecError> {
    e.execute(&request(data, Op::TabReady(generation), BROWSER))
}

// test_solo_reborn.RebornTest.test_tab_ready_after_cancelled_preparation_is_idempotent
#[test]
fn reborn_tab_ready_after_cancelled_preparation_is_idempotent() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    for _ in 0..2 {
        let g = e.generation;
        assert_eq!(tab_ready(&mut e, &data, g), Ok(true));
    }
    assert_eq!(off(&mut e), Ok(true));
}

// test_solo_reborn.RebornTest.test_tab_exception_keeps_original_during_capture
#[test]
fn reborn_tab_exception_keeps_original_during_capture() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    assert_eq!(tab(&mut e, &data, false, None), Ok(true));
    e.capture().unwrap();
    assert!(e.families[0].blocked.is_empty());
    assert!(!e.undo["b:1"].original);
    assert_eq!(tab(&mut e, &data, true, None), Ok(true));
    let g = e.generation;
    assert_eq!(tab_ready(&mut e, &data, g), Ok(true));
    assert_eq!(off(&mut e), Ok(true));
    assert!(!muted(&data, "b:1"));
}

// test_solo_reborn.RebornTest.test_tab_restore_blocks_background_unmute
#[test]
fn reborn_tab_restore_blocks_background_unmute() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    assert_eq!(tab(&mut e, &data, false, None), Ok(true));
    assert_eq!(tab(&mut e, &data, true, None), Ok(true)); // 終わる直前の黙らせ直しを確かめた
    reborn(&data, REBORN);
    e.capture().unwrap();
    assert_eq!(tab(&mut e, &data, true, None), Ok(true));
    assert_eq!(off(&mut e), Ok(false)); // 拡張の戻しがまだ終わっていない
    e.capture().unwrap();
    assert!(muted(&data, "b:2"));
    let g = e.generation;
    assert_eq!(tab_ready(&mut e, &data, g), Ok(true));
    e.capture().unwrap();
    assert!(!muted(&data, "b:2"));
    assert_eq!(e.solo_key, None);
}

// test_solo_reborn.RebornTest.test_stale_tab_ready_keeps_current_guard_and_background_muted
#[test]
fn reborn_stale_tab_ready_keeps_current_guard_and_background_muted() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    let old = e.generation;
    assert_eq!(off(&mut e), Ok(true));
    solo(&mut e, &data, "c");
    let generation = e.generation;
    assert!(generation > old);
    assert_eq!(tab(&mut e, &data, false, None), Ok(true));
    assert_eq!(tab(&mut e, &data, true, None), Ok(true));
    reborn(&data, REBORN);
    e.capture().unwrap();
    assert_eq!(off(&mut e), Ok(false)); // 拡張が今のタブの戻しをまだ確かめていない
    assert!(e.undo.contains_key("b:2"));
    let before = lock(&data).order.clone();
    let _ = tab_ready(&mut e, &data, old);
    // 断られたかだけでなく、古い知らせが守りを外していないこと
    assert_eq!(e.tab_guard.get(BROWSER), Some(&generation));
    e.capture().unwrap();
    assert!(muted(&data, "b:2"));
    assert_eq!(lock(&data).order, before);
    // 今の世代の知らせなら守りを外し、そのあとの背景の取得で戻せる
    assert_eq!(tab_ready(&mut e, &data, generation), Ok(true));
    e.capture().unwrap();
    assert!(!muted(&data, "b:2"));
}

// test_solo_reborn.RebornTest.test_tab_remute_absent_session_allows_extension_restore
#[test]
fn reborn_tab_remute_absent_session_allows_extension_restore() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    assert_eq!(tab(&mut e, &data, false, None), Ok(true));
    del(&data, "b:1");
    assert_eq!(tab(&mut e, &data, true, None), Ok(true));
    let g = e.generation;
    assert_eq!(tab_ready(&mut e, &data, g), Ok(true));
    assert_eq!(off(&mut e), Ok(true));
    reborn(&data, REBORN);
    e.capture().unwrap();
    // 最後に確かめた書き込みは一時的な解除。黙らせ直しが無ければ、引継ぎの根拠にしない
    assert!(muted(&data, "b:2"));
    assert!(
        e.restore_note.contains("自動で戻せません"),
        "{}",
        e.restore_note
    );
}

// test_solo_reborn.RebornTest.test_old_generation_and_unowned_tab_operation_rejected
#[test]
fn reborn_old_generation_and_unowned_tab_operation_rejected() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    let old = e.generation - 1;
    assert_eq!(
        tab(&mut e, &data, false, Some(old)),
        Err(ExecError::Rejected(ERR_TAB_GENERATION.to_owned()))
    );
    reborn(
        &data,
        Reborn {
            muted: false,
            ..REBORN
        },
    );
    assert_eq!(
        tab(&mut e, &data, true, None),
        Err(ExecError::Rejected(ERR_TAB_OWNERSHIP.to_owned()))
    );
    assert_eq!(writes(&data, "b:2", true), 0);
}

// test_solo_reborn.RebornTest.test_unconfirmed_remute_is_not_transferred
#[test]
fn reborn_unconfirmed_remute_is_not_transferred() {
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    assert_eq!(tab(&mut e, &data, false, None), Ok(true));
    lock(&data).raise_after.insert("b:1".to_owned());
    assert_eq!(tab(&mut e, &data, true, None), Ok(false));
    reborn(&data, REBORN);
    e.capture().unwrap();
    assert!(!e.undo.contains_key("b:2"));
    assert_eq!(off(&mut e), Ok(true));
    assert!(muted(&data, "b:2"));
}

#[test]
fn tab_ready_rejects_old_generation_even_without_guard() {
    // 守りが無いときも、古い世代の「戻し終えた」は断る(Python 版: value != generation)。
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    let old = e.generation - 1;
    assert_eq!(
        tab_ready(&mut e, &data, old),
        Err(ExecError::Rejected(ERR_TAB_GENERATION.to_owned()))
    );
}

#[test]
fn tab_ready_rejects_when_guard_belongs_to_another_generation() {
    // 前のソロで守ったまま(例外の戻しが済んでいない)のブラウザへ、今の世代の「戻し終えた」が来ても外さない。
    let (mut e, data) = engine(); // 弱い key("b")なので戻しの予定は作られず、解除は通る
    super::solo(&mut e, &data, "a").unwrap();
    let first = e.generation;
    let unmute = request(
        &data,
        Op::TabMute {
            generation: first,
            muted: false,
        },
        "b",
    );
    assert_eq!(e.execute(&unmute), Ok(true));
    assert_eq!(e.tab_guard.get("b"), Some(&first));
    assert_eq!(off(&mut e), Ok(true));
    super::solo(&mut e, &data, "c").unwrap();
    let now = e.generation;
    assert!(now > first);
    assert_eq!(
        e.execute(&request(&data, Op::TabReady(now), "b")),
        Err(ExecError::Rejected(ERR_TAB_GENERATION.to_owned()))
    );
    assert_eq!(e.tab_guard.get("b"), Some(&first));
}

#[test]
fn tab_mute_rejects_session_owned_by_older_solo() {
    // 所有記録があっても、前の世代のものなら、この例外では書かない。
    let (mut e, data) = setup();
    solo(&mut e, &data, "a");
    e.undo.get_mut("b:1").unwrap().generation = 0;
    assert_eq!(
        tab(&mut e, &data, false, None),
        Err(ExecError::Rejected(ERR_TAB_OWNERSHIP.to_owned()))
    );
    assert!(muted(&data, "b:1"));
}
