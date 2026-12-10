//! 段階2e: タブ単位の例外(ソロ中に、黙らせたブラウザの1つのタブだけを聞く)。
//!
//! 本物のワーカーと偽の backend に、ペインと偽の拡張(命令を覚えて、返事はテストが返す)をつなぐ。
//! - Python 版 `test_2_master_solo` の SoloTabMuteTest。Python 版は同期の偽物(ペインが自分でブラウザを外す古い道)
//!   で書かれていた。Rust 版はワーカーと拡張の道しか持たないので、同じ場面を本物の順番で確かめる。
//! - `test_audio_worker` の PaneAsyncTest のタブのソロの3件。
//! - `test_reconnect_order` のうち、終了に関係しない7件(終了の分は段階2f)。
//! - `test_solo_endpoint` のタブの例外中に出力先が替わる3件と、BrowserFamilyEndpointTest の2件。

use super::*;
use crate::bridge::{MediaLength, TabInfo, Target};
use crate::pane::Key;
use crate::pane::tab_solo::TabSoloPhase;
use crate::pane::tabs::TabOp;

/// 偽の拡張に届いた命令。
#[derive(Debug, Clone, PartialEq)]
enum Ext {
    Start(i64, String),
    Restore(i64),
    Mute(i64, bool),
    Other(i64),
}

struct X {
    p: PaneHarness,
    calls: Vec<Ext>,
    last_id: u64,
}

impl X {
    /// ブラウザ(key `helium`)の音声と、拡張につながった状態で開く。
    fn new(tabs: Vec<TabInfo>) -> Self {
        Self::with(Harness::new(), "helium", tabs)
    }

    fn with(h: Harness, browser: &str, tabs: Vec<TabInfo>) -> Self {
        lock(&h.data).add("helium:1", browser, 0.5);
        let mut p = PaneHarness::new_with(h, |pane, now| {
            pane.set_tabs_enabled(true);
            pane.set_connected(true);
            pane.set_protocol_ok(Some(true));
            pane.set_tabs(tabs, now);
        });
        assert!(p.until(|p| p.pane.rows.iter().any(|r| r.key == browser)));
        X {
            p,
            calls: Vec::new(),
            last_id: 0,
        }
    }

    /// 窓の側の代わり: ペインが積んだ拡張への命令を送り(番号を返す)、ワーカーへの頼みを送る。
    fn send(&mut self) {
        for c in self.p.pane.take_tab_commands() {
            self.last_id += 1;
            let call = match &c.op {
                TabOp::SoloStart => Ext::Start(
                    c.tab.id,
                    c.tab
                        .target
                        .as_ref()
                        .map(|t| t.gen_id.clone())
                        .unwrap_or_default(),
                ),
                TabOp::SoloRestore(id) => Ext::Restore(*id),
                TabOp::Mute(m) => Ext::Mute(c.tab.id, *m),
                _ => Ext::Other(c.tab.id),
            };
            self.calls.push(call);
            self.p
                .pane
                .track_tab_command(self.last_id, &c.key, c.op.name());
        }
        self.p.pane.flush_tab_solo_audio(&mut self.p.h.s);
        for line in self.p.pane.take_tab_solo_log() {
            self.p.h.events.push(AudioEvent::Log(line));
        }
    }

    /// 結果を受け取り、積んだものを送る。
    fn step(&mut self) {
        self.p.step();
        self.send();
    }

    fn until(&mut self, cond: impl Fn(&Self) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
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

    /// 拡張の返事(Python 版の `pane.on_command_result`)。
    fn reply(&mut self, id: u64, ok: bool, error: &str) {
        let clock = self.p.clock;
        let handled = self
            .p
            .pane
            .tab_solo_result(id, ok, error, &mut self.p.h.s, clock);
        if handled.is_none() {
            self.p.pane.tab_result(id, ok, error, clock);
        }
        self.send();
    }

    fn solo(&mut self, key: &str) {
        let i = self.p.index(key);
        self.p.pane.toggle_solo(i, &mut self.p.h.s, self.p.clock);
        self.send();
        assert!(self.until(|x| !x.p.pane.has_waiting()));
    }

    fn m(&mut self, key: &str) {
        let i = self.p.index(key);
        self.p.pane.toggle_mute(i, &mut self.p.h.s, self.p.clock);
        self.send();
    }

    fn muted(&self, token: &str) -> bool {
        lock(&self.p.h.data).rec(token).unwrap().muted
    }

    fn phase(&self) -> TabSoloPhase {
        self.p.pane.tab_solo_phase()
    }

    /// 「ブラウザを戻し終えた」までの往復: 返事を待って、届いた番号へ ok を返す。
    fn answer_last(&mut self, ok: bool, error: &str) {
        let id = self.last_id;
        self.reply(id, ok, error);
    }

    fn settle(&mut self) {
        assert!(self.until(|x| !x.p.pane.has_waiting() && x.p.h.s.polls.is_empty()));
        thread::sleep(Duration::from_millis(30));
        self.step();
    }
}

fn tab(id: i64, gen_id: &str, muted: bool) -> TabInfo {
    TabInfo {
        id,
        window_id: 1,
        index: id,
        title: "動画".to_owned(),
        favicon: String::new(),
        audible: !muted,
        muted,
        discarded: false,
        frozen: false,
        target: Some(Target {
            frame_id: 0,
            gen_id: gen_id.to_owned(),
            eid: 1,
            volume: 0.5,
            muted: false,
            paused: false,
            current_time: 0.0,
            duration: MediaLength::Unknown,
            seekable: true,
            advancing: None,
        }),
        kept: false,
        diag: None,
    }
}

/// a でソロにしてから、タブ1で例外を始め、聞いている(Active)まで進める。
fn active(x: &mut X) {
    x.solo("a");
    assert!(x.muted("helium:1"));
    x.m("tab:1");
    assert_eq!(x.calls.last(), Some(&Ext::Start(1, "g1".to_owned())));
    x.answer_last(true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    assert!(!x.muted("helium:1"));
}

// ---- SoloTabMuteTest(test_2_master_solo)----

// test_2_master_solo.SoloTabMuteTest.test_m_on_tab_unmutes_quiet_browser
#[test]
fn solo_tab_m_on_tab_unmutes_quiet_browser() {
    let mut x = X::new(vec![tab(1, "g1", false), tab(2, "g2", true)]);
    active(&mut x);
    // タブはもともとミュートでないので、タブのミュートには触らない(拡張の例外の命令だけ)
    assert!(!x.calls.iter().any(|c| matches!(c, Ext::Mute(..))));
    assert!(x.until(|x| !x.p.row("helium").muted));
    assert!(!x.p.row("tab:1").dimmed);
    assert!(!x.p.row("helium").dimmed);
    assert!(x.muted("b:1")); // ほかのソロはそのまま
    // ソロを解くと、タブの例外を止めて(黙らせ直し → タブの戻し)から解く
    let a = x.p.index("a");
    x.p.pane.toggle_solo(a, &mut x.p.h.s, x.p.clock);
    x.send();
    assert!(x.until(|x| x.calls.last() == Some(&Ext::Restore(1))));
    x.answer_last(true, "");
    assert!(x.until(|x| x.p.h.s.solo_key().is_none() && !x.p.pane.has_waiting()));
    assert!(!x.muted("helium:1")); // 元の値(鳴る)に戻った
    assert!(!x.muted("b:1"));
}

// test_2_master_solo.SoloTabMuteTest.test_m_on_muted_tab_also_unmutes_tab
#[test]
fn solo_tab_m_on_muted_tab_starts_exception_for_that_tab() {
    // Python 版(同期の古い道)はタブのミュートも直接外していた。拡張の例外の命令(soloTabStart)が、
    // 選んだタブを鳴らし、ほかのタブを黙らせる。ペインはその命令をそのタブへ送る。
    let mut x = X::new(vec![tab(1, "g1", false), tab(2, "g2", true)]);
    x.solo("a");
    x.m("tab:2");
    assert_eq!(x.calls, [Ext::Start(2, "g2".to_owned())]);
    x.answer_last(true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    assert!(!x.muted("helium:1"));
}

// test_2_master_solo.SoloTabMuteTest.test_without_solo_m_is_tab_mute
#[test]
fn solo_tab_without_solo_m_is_tab_mute() {
    let mut x = X::new(vec![tab(1, "g1", false)]);
    x.m("tab:1");
    assert_eq!(x.calls, [Ext::Mute(1, true)]);
    assert!(!x.muted("helium:1"));
}

// test_2_master_solo.SoloTabMuteTest.test_after_browser_audible_m_is_tab_mute_again
#[test]
fn solo_tab_second_m_on_same_tab_ends_exception() {
    // Python 版の同期の古い道では「2回目はタブのミュート」だった。例外の道では、同じタブの2回目の M は
    // 例外を止める(ブラウザを黙らせ直し、タブのミュートを戻す)。
    let mut x = X::new(vec![tab(1, "g1", false)]);
    active(&mut x);
    x.m("tab:1");
    assert!(x.until(|x| x.calls.last() == Some(&Ext::Restore(1))));
    assert!(x.muted("helium:1")); // タブを戻す前に、ブラウザを黙らせ直した
    x.answer_last(true, "");
    assert_eq!(x.phase(), TabSoloPhase::Idle);
    assert_eq!(x.p.h.s.solo_key(), Some("a"));
}

// test_2_master_solo.SoloTabMuteTest.test_without_solo_muted_browser_is_left_alone
#[test]
fn solo_tab_without_solo_muted_browser_is_left_alone() {
    // ソロでなければ、ブラウザを手でミュートしていても、タブの M はタブ単位のまま
    let mut x = X::new(vec![tab(1, "g1", false)]);
    x.p.mute("helium");
    assert!(x.until(|x| x.muted("helium:1") && !x.p.pane.has_waiting()));
    x.m("tab:1");
    assert_eq!(x.calls, [Ext::Mute(1, true)]);
    assert!(x.muted("helium:1"));
}

// test_2_master_solo.SoloTabMuteTest.test_browser_solo_then_muted_by_hand_is_left_alone
#[test]
fn solo_tab_browser_solo_then_muted_by_hand_is_left_alone() {
    // ブラウザ自身がソロのときは、ソロで黙らせたのではない。手でミュートしたブラウザは触らない
    let mut x = X::new(vec![tab(1, "g1", false)]);
    x.solo("helium");
    x.p.mute("helium");
    assert!(x.until(|x| x.muted("helium:1") && !x.p.pane.has_waiting()));
    x.m("tab:1");
    assert_eq!(x.calls, [Ext::Mute(1, true)]);
    assert!(x.muted("helium:1"));
}

// test_2_master_solo.SoloTabMuteTest.test_solo_on_browser_keeps_tab_mute
#[test]
fn solo_tab_solo_on_browser_keeps_tab_mute() {
    let mut x = X::new(vec![tab(1, "g1", false)]);
    x.solo("helium");
    x.m("tab:1");
    assert_eq!(x.calls, [Ext::Mute(1, true)]);
}

// ---- PaneAsyncTest のタブのソロの3件(test_audio_worker)----

// test_audio_worker.PaneAsyncTest.test_tab_solo_mutes_other_tabs_before_browser_and_restores_in_reverse_order
#[test]
fn pane_async_tab_solo_mutes_other_tabs_before_browser_and_restores_in_reverse_order() {
    let mut x = X::new(vec![tab(1, "page1", true)]);
    x.solo("a");
    assert!(x.p.row("helium").muted);
    x.m("tab:1");
    assert_eq!(x.calls, [Ext::Start(1, "page1".to_owned())]);
    assert!(!x.p.pane.has_waiting()); // 拡張の返事の前に、ワーカーへ解除も頼まない
    assert!(x.muted("helium:1")); // 拡張の返事の前に、ブラウザを外さない
    // 準備の間に、タブの中の動画が替わった → 戻す
    let clock = x.p.clock;
    x.p.pane.set_tabs(vec![tab(1, "page2", true)], clock);
    x.reply(1, true, "");
    assert_eq!(x.calls[1..], [Ext::Restore(1)]);
    x.reply(2, true, "");
    x.settle();
    assert!(x.muted("helium:1"));
    x.m("tab:1");
    assert_eq!(x.calls.last(), Some(&Ext::Start(1, "page2".to_owned())));
    x.reply(3, true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    assert!(!x.muted("helium:1"));
    x.m("tab:1");
    assert!(x.until(|x| x.calls.last() == Some(&Ext::Restore(1))));
    assert!(x.muted("helium:1")); // タブを戻す前に、ブラウザを黙らせ直す
    x.reply(4, true, "");
    assert_eq!(x.phase(), TabSoloPhase::Idle);
    x.p.pane.unsolo(&mut x.p.h.s, x.p.clock);
    assert!(x.until(|x| x.p.h.s.solo_key().is_none()));
    assert!(!x.muted("helium:1"));
}

// test_audio_worker.PaneAsyncTest.test_tab_solo_restore_failure_keeps_browser_and_retries
#[test]
fn pane_async_tab_solo_restore_failure_keeps_browser_and_retries() {
    let mut x = X::new(vec![tab(1, "g1", false)]);
    active(&mut x);
    lock(&x.p.h.data).fail.insert("helium:1".to_owned());
    x.p.pane.stop_tab_solo(None);
    x.send();
    assert!(x.until(|x| !x.p.pane.tab_solo_error().is_empty()));
    assert_eq!(x.phase(), TabSoloPhase::Active);
    lock(&x.p.h.data).fail.clear();
    // 続き(ここでは解除)は、失敗した戻しの後の再試行では実行しない
    x.p.pane
        .stop_tab_solo(Some(crate::pane::tab_solo::Next::Unsolo));
    x.send();
    assert!(x.until(|x| x.calls.last() == Some(&Ext::Restore(1))));
    assert!(x.muted("helium:1"));
    let id = x.last_id;
    x.reply(id, false, "restore failed");
    assert_eq!(x.phase(), TabSoloPhase::RestorePending);
    assert!(x.muted("helium:1"));
    x.p.pane.stop_tab_solo(None);
    x.send();
    assert_eq!(x.calls.last(), Some(&Ext::Restore(1)));
    let id = x.last_id;
    x.reply(id, true, "");
    assert_eq!(x.phase(), TabSoloPhase::Idle);
    x.settle();
    assert_eq!(x.p.h.s.solo_key(), Some("a")); // 解除は走らなかった
}

// test_audio_worker.PaneAsyncTest.test_second_tab_m_during_preparation_cancels_exception
#[test]
fn pane_async_second_tab_m_during_preparation_cancels_exception() {
    let mut x = X::new(vec![tab(1, "g1", false)]);
    x.solo("a");
    x.m("tab:1");
    x.m("tab:1");
    x.reply(1, true, "");
    assert!(!x.p.pane.has_waiting()); // 取り消したので、ブラウザの解除は頼まない
    assert_eq!(x.calls.last(), Some(&Ext::Restore(1)));
    assert!(x.muted("helium:1"));
    x.reply(2, true, "");
    assert_eq!(x.phase(), TabSoloPhase::Idle);
    x.settle();
    assert!(x.muted("helium:1"));
}

// ---- ReconnectOrderTest(test_reconnect_order)----

/// 戻しを待っている(restore_pending)形を作る: 例外中に拡張が切れた。
fn pending() -> X {
    let mut x = X::new(vec![tab(7, "g7", false)]);
    x.solo("a");
    x.m("tab:7");
    x.answer_last(true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    // 切れる → 黙らせ直し → 戻しは拡張がつながるまで待つ
    x.p.pane.set_connected(false);
    x.p.pane.set_protocol_ok(None);
    x.send();
    assert!(x.until(|x| x.phase() == TabSoloPhase::RestorePending));
    x.calls.clear();
    x
}

// test_reconnect_order.ReconnectOrderTest.test_restore_waits_for_matching_hello
#[test]
fn reconnect_restore_waits_for_matching_hello() {
    let mut x = pending();
    x.p.pane.set_connected(true); // つながった知らせ → 版はまだ(None)の順
    x.p.pane.set_protocol_ok(None);
    x.send();
    assert!(x.calls.is_empty());
    x.p.pane.set_protocol_ok(Some(false)); // 版違い: 送っても断られる
    x.send();
    assert!(x.calls.is_empty());
    x.p.pane.set_protocol_ok(Some(true));
    x.send();
    assert_eq!(x.calls, [Ext::Restore(7)]);
    assert_eq!(x.phase(), TabSoloPhase::Restoring);
}

// test_reconnect_order.ReconnectOrderTest.test_stop_while_hello_pending_does_not_send
#[test]
fn reconnect_stop_while_hello_pending_does_not_send() {
    let mut x = pending();
    x.p.pane.set_connected(true);
    x.p.pane.set_protocol_ok(None);
    x.p.pane.stop_tab_solo(None);
    x.send();
    assert!(x.calls.is_empty());
    x.p.pane.set_protocol_ok(Some(true));
    x.send();
    assert_eq!(x.calls, [Ext::Restore(7)]);
}

// test_reconnect_order.ReconnectOrderTest.test_disconnect_resets_and_next_hello_restores
#[test]
fn reconnect_disconnect_resets_and_next_hello_restores() {
    let mut x = pending();
    x.p.pane.set_connected(true);
    x.p.pane.set_protocol_ok(Some(true));
    x.send();
    assert_eq!(x.calls, [Ext::Restore(7)]);
    let id = x.last_id;
    x.reply(id, false, "disconnected"); // 返事の前に切れた
    assert_eq!(x.phase(), TabSoloPhase::RestorePending);
    x.p.pane.set_connected(false);
    x.p.pane.set_protocol_ok(None);
    x.p.pane.set_connected(true);
    x.p.pane.set_protocol_ok(None);
    x.send();
    assert_eq!(x.calls, [Ext::Restore(7)]);
    x.p.pane.set_protocol_ok(Some(true));
    x.send();
    assert_eq!(x.calls, [Ext::Restore(7), Ext::Restore(7)]);
}

// test_reconnect_order.ReconnectOrderTest.test_invalidated_before_hello_is_handled_after_hello
#[test]
fn reconnect_invalidated_before_hello_is_handled_after_hello() {
    let mut x = X::new(vec![]);
    x.p.pane.set_protocol_ok(None);
    x.p.pane.on_tab_solo_invalidated("browser restarted");
    x.send();
    assert!(x.calls.is_empty());
    x.p.pane.set_protocol_ok(Some(true));
    x.send();
    assert_eq!(x.calls, [Ext::Restore(0)]); // 前回の戻しの記録だけが残った場合の頼み
    x.p.pane.set_protocol_ok(Some(true)); // 同じ知らせで二度頼まない
    x.send();
    assert_eq!(x.calls, [Ext::Restore(0)]);
}

// test_reconnect_order.ReconnectOrderTest.test_invalidated_after_hello_is_immediate
#[test]
fn reconnect_invalidated_after_hello_is_immediate() {
    let mut x = X::new(vec![]);
    x.p.pane.on_tab_solo_invalidated("browser restarted");
    x.send();
    assert_eq!(x.calls, [Ext::Restore(0)]);
}

// test_reconnect_order.ReconnectOrderTest.test_active_disconnect_waits_for_browser_remute_even_if_hello_arrives_first
#[test]
fn reconnect_active_disconnect_waits_for_browser_remute_even_if_hello_arrives_first() {
    let mut x = X::new(vec![tab(7, "g7", false)]);
    x.solo("a");
    x.m("tab:7");
    x.answer_last(true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    x.calls.clear();
    let gate = Arc::new(Gate::default());
    lock(&x.p.h.data).mute_gate = Some(Arc::clone(&gate)); // 黙らせ直しの結果を遅らせる
    x.p.pane.set_connected(false);
    x.p.pane.set_protocol_ok(None);
    x.send();
    assert_eq!(x.phase(), TabSoloPhase::Restoring);
    x.p.pane.set_connected(true);
    x.p.pane.set_protocol_ok(None);
    x.p.pane.set_protocol_ok(Some(true));
    x.p.pane.on_tab_solo_invalidated("saved records");
    x.send();
    assert!(x.calls.is_empty()); // 黙らせ直しを確かめるまでは、タブの戻しを送らない
    gate.open();
    assert!(x.until(|x| x.calls == [Ext::Restore(7)]));
    let id = x.last_id;
    x.reply(id, true, "");
    assert_eq!(x.phase(), TabSoloPhase::Idle);
}

// test_reconnect_order.ReconnectOrderTest.test_records_only_failure_survives_and_unsolo_retries_without_browser_ownership
#[test]
fn reconnect_records_only_failure_survives_and_unsolo_retries_without_browser_ownership() {
    let mut x = X::new(vec![]);
    x.solo("a");
    let releases = |x: &X| {
        x.p.h
            .events
            .iter()
            .filter(|e| matches!(e, AudioEvent::Log(l) if l.starts_with("solo release")))
            .count()
    };
    let before = releases(&x);
    x.p.pane
        .on_tab_solo_invalidated("extension tab mute records unavailable");
    x.send();
    assert_eq!(x.calls, [Ext::Restore(0)]);
    assert_eq!(x.phase(), TabSoloPhase::Restoring);
    x.reply(1, false, "tab mute records unavailable");
    assert_eq!(x.phase(), TabSoloPhase::RestorePending);
    assert!(
        x.p.pane.status.contains("復元を確認できません"),
        "{}",
        x.p.pane.status
    );
    x.p.pane.unsolo(&mut x.p.h.s, x.p.clock);
    x.send();
    assert_eq!(x.calls, [Ext::Restore(0), Ext::Restore(0)]);
    x.settle();
    assert_eq!(releases(&x), before); // 拡張が確かめるまで、ソロを解かない
    x.reply(2, true, "");
    assert_eq!(x.phase(), TabSoloPhase::Idle);
    assert!(x.p.pane.tab_solo_error().is_empty());
    assert!(x.until(|x| x.p.h.s.solo_key().is_none()));
}

// ---- test_solo_endpoint のタブの例外の分 ----

fn move_to(data: &Arc<Mutex<Data>>, endpoint: &str) {
    let mut d = lock(data);
    d.endpoint = endpoint.to_owned();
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

// test_solo_endpoint.PaneEndpointTest.test_endpoint_change_during_tab_exception_restores_tabs_and_unsolos
#[test]
fn solo_endpoint_change_during_tab_exception_restores_tabs_and_unsolos() {
    // R1(11/21 査読): タブの例外中に出力先が替わっても、タブの戻し → ソロの解除まで進む
    let mut x = X::new(vec![tab(7, "g7", false)]);
    x.solo("a");
    x.m("tab:7");
    x.answer_last(true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    move_to(&x.p.h.data, "dev-b");
    assert!(x.until(|x| x.calls.last() == Some(&Ext::Restore(7)))); // タブの戻しを頼んだ
    assert!(x.p.h.s.solo_key().is_some()); // タブを戻すまではソロを解かない
    let id = x.last_id;
    x.reply(id, true, "");
    assert!(x.until(|x| x.p.h.s.solo_key().is_none()));
    assert_eq!(x.phase(), TabSoloPhase::Idle);
    assert!(!x.muted("helium:1")); // 元の出力先のブラウザは元の値(鳴る)
    assert!(!x.p.h.s.solo().restore_note.contains("自動で戻せません"));
    let writes = lock(&x.p.h.data).order.clone();
    assert!(
        !writes
            .iter()
            .any(|(k, v)| *k == "mute" && v == "helium:dev-b true")
    ); // 新しい出力先には書かない
}

// test_solo_endpoint.PaneEndpointTest.test_tab_restore_failure_then_reconnect_success_still_unsolos
#[test]
fn solo_endpoint_tab_restore_failure_then_reconnect_success_still_unsolos() {
    // F2(11/24 査読): 出力先の変化で止めた例外の戻しが一度失敗しても、つなぎ直して成功したらソロを解く
    let mut x = X::new(vec![tab(7, "g7", false)]);
    x.solo("a");
    x.m("tab:7");
    x.answer_last(true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    move_to(&x.p.h.data, "dev-b");
    assert!(x.until(|x| x.calls.last() == Some(&Ext::Restore(7))));
    let id = x.last_id;
    x.reply(id, false, "disconnected"); // 戻しの返事の前に切れた
    assert_eq!(x.phase(), TabSoloPhase::RestorePending);
    x.p.pane.set_connected(false);
    x.p.pane.set_protocol_ok(None);
    x.p.pane.set_connected(true);
    x.p.pane.set_protocol_ok(Some(true)); // 同じ出力先(dev-b)のままつなぎ直す
    x.send();
    assert_eq!(x.calls.iter().filter(|c| **c == Ext::Restore(7)).count(), 2);
    let id = x.last_id;
    x.reply(id, true, "");
    assert!(x.until(|x| x.p.h.s.solo_key().is_none()));
    assert_eq!(x.phase(), TabSoloPhase::Idle);
    assert!(!x.muted("helium:1"));
    assert!(!x.muted("system:1")); // ソロで黙らせた元の機器のシステム音も戻る
}

const BROWSER: &str = r"c:\apps\helium\chrome.exe";

/// ブラウザを本物の形(フルパスの key・系統つき)にする: 戻しの予定(RestoreFamily)まで作られる。
fn browser_family() -> X {
    let h = Harness::new();
    lock(&h.data)
        .identifiers
        .insert("helium:1".to_owned(), "browser-session".to_owned());
    X::with(h, BROWSER, vec![tab(7, "g7", false)])
}

// test_solo_endpoint.BrowserFamilyEndpointTest.test_exception_unmute_is_not_an_external_unmute
#[test]
fn solo_endpoint_exception_unmute_is_not_an_external_unmute() {
    // 11/24 PC-A: 出力先が替わって止めた例外の後、例外で外したままのブラウザを「外の解除」と取り違え、
    // 「再起動後のミュートを自動で戻せません」がペインに残り続けた。
    let mut x = browser_family();
    x.solo("a");
    x.m("tab:7");
    x.answer_last(true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    move_to(&x.p.h.data, "dev-b");
    assert!(x.until(|x| x.calls.last() == Some(&Ext::Restore(7))));
    let id = x.last_id;
    x.reply(id, true, "");
    assert!(x.until(|x| x.p.h.s.solo_key().is_none()));
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1500) {
        x.step(); // 背景の取り直しを何回か通す
        thread::sleep(Duration::from_millis(10));
    }
    let logs: Vec<&String> =
        x.p.h
            .events
            .iter()
            .filter_map(|e| match e {
                AudioEvent::Log(l) => Some(l),
                _ => None,
            })
            .collect();
    assert!(
        !logs.iter().any(|l| l.contains("solo restore blocked")),
        "{logs:?}"
    );
    assert!(
        logs.iter().any(|l| l.contains("reason=exception-unmuted")),
        "{logs:?}"
    );
    assert!(!x.p.h.s.solo().restore_note.contains("自動で戻せません"));
    assert!(!x.p.pane.status.contains("自動で戻せません"));
    assert!(!x.muted("helium:1"));
}

// test_solo_endpoint.BrowserFamilyEndpointTest.test_external_unmute_after_exception_remute_still_blocks
#[test]
fn solo_endpoint_external_unmute_after_exception_remute_still_blocks() {
    // 例外をふつうに止めた(黙らせ直した)あとの外の解除は、例外の解除と取り違えない
    let mut x = browser_family();
    x.solo("a");
    x.m("tab:7");
    x.answer_last(true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    x.m("tab:7"); // 止める: 黙らせ直し → タブの戻し → 戻し終えた
    assert!(x.until(|x| x.calls.last() == Some(&Ext::Restore(7))));
    let id = x.last_id;
    x.reply(id, true, "");
    x.settle();
    lock(&x.p.h.data).rec("helium:1").unwrap().muted = false; // ほかのミキサーで外した
    let id = x.p.h.s.request(Op::Unsolo, "a");
    assert!(x.until(|x| x.p.h.has(id, CommandStatus::Done)));
    let logs: Vec<String> =
        x.p.h
            .events
            .iter()
            .filter_map(|e| match e {
                AudioEvent::Log(l) => Some(l.clone()),
                _ => None,
            })
            .collect();
    assert!(
        logs.iter()
            .any(|l| l.contains("solo restore blocked") && l.contains("external unmute")),
        "{logs:?}"
    );
    assert!(
        !logs.iter().any(|l| l.contains("exception-unmuted")),
        "{logs:?}"
    );
}

#[test]
fn solo_tab_offline_says_so_and_does_nothing() {
    // 拡張がつながっていなければ、例外を始めない(行に知らせる)
    let mut x = X::new(vec![tab(1, "g1", false)]);
    x.solo("a");
    x.p.pane.set_connected(false);
    x.m("tab:1");
    assert!(x.calls.is_empty());
    assert_eq!(x.phase(), TabSoloPhase::Idle);
    let note = x.p.row("tab:1").note.as_ref().map(|n| n.text.clone());
    assert!(note.is_some_and(|n| n.contains("未接続")));
    let _ = Key::M;
}

#[test]
fn solo_tab_ready_releases_guard_so_unsolo_restores_real_browser() {
    // 拡張がタブを戻し終えたら「戻し終えた」(TabReady)を伝える。伝えないと、ワーカーはブラウザへの書き込みを
    // 守ったまま(tab_guard)になり、ソロを解いてもブラウザのミュートを戻せない。
    let mut x = browser_family();
    x.solo("a");
    x.m("tab:7");
    x.answer_last(true, "");
    assert!(x.until(|x| x.phase() == TabSoloPhase::Active));
    x.m("tab:7"); // ふつうに止める
    assert!(x.until(|x| x.calls.last() == Some(&Ext::Restore(7))));
    let id = x.last_id;
    x.reply(id, true, "");
    x.settle();
    x.p.pane.unsolo(&mut x.p.h.s, x.p.clock);
    x.send();
    assert!(x.until(|x| x.p.h.s.solo_key().is_none()));
    assert!(!x.muted("helium:1"));
}

// ---- 段階2f: 終了の前にタブのミュートを戻す(ペイン+QuitFlow)----

use crate::pane::tab_solo::Next;
use crate::quit::{NOTE_TAB_FAILED, NOTE_TAB_OFFLINE, QuitAction, QuitFlow};

/// 常駐の代わり: QuitFlow が返したことのうち、ペインに頼むものだけを行う。
fn run_quit(x: &mut X, actions: &[QuitAction]) {
    for a in actions {
        if *a == QuitAction::StopTabSoloThenShutdown {
            x.p.pane.stop_tab_solo(Some(Next::Quit));
            x.send();
        }
    }
}

// test_audio_worker.ControllerAsyncTest.test_quit_while_tab_restore_pending_offline_notifies_and_waits
#[test]
fn quit_while_tab_restore_pending_offline_notifies_and_waits() {
    let mut x = pending(); // 例外中に拡張が切れて、戻しを待っている
    let mut q = QuitFlow::new();
    let actions = q.quit(x.phase(), x.p.pane.is_ext_ready());
    assert!(actions.contains(&QuitAction::Notify(NOTE_TAB_OFFLINE.to_owned())));
    run_quit(&mut x, &actions);
    assert!(x.calls.is_empty());
    assert!(!x.p.pane.take_quit_ready());
    x.p.pane.set_connected(true);
    x.send();
    assert!(x.calls.is_empty()); // つながっただけ(hello の前)では戻しを送らない
    x.p.pane.set_protocol_ok(Some(true));
    x.send();
    assert_eq!(x.calls, [Ext::Restore(7)]);
    assert!(!x.p.pane.take_quit_ready());
    let id = x.last_id;
    x.reply(id, true, "");
    assert!(x.p.pane.take_quit_ready());
    assert_eq!(q.tab_solo_restored(), [QuitAction::ShutdownAudio]);
}

// test_reconnect_order.ReconnectOrderTest.test_records_only_failure_blocks_exit_and_second_quit_retries
#[test]
fn quit_records_only_failure_blocks_exit_and_second_quit_retries() {
    let mut x = X::new(vec![]);
    let mut q = QuitFlow::new();
    x.p.pane.on_tab_solo_invalidated("saved records");
    x.send();
    let actions = q.quit(x.phase(), x.p.pane.is_ext_ready()); // 返事はまだ
    run_quit(&mut x, &actions);
    assert!(!x.p.pane.take_quit_ready());
    x.reply(1, false, "unreadable");
    let failure = x.p.pane.take_tab_solo_failure();
    assert!(failure.is_some());
    assert_eq!(
        q.tab_solo_restore_failed(),
        [QuitAction::Notify(NOTE_TAB_FAILED.to_owned())]
    );
    assert!(!q.is_quitting());
    assert_eq!(x.phase(), TabSoloPhase::RestorePending);
    let actions = q.quit(x.phase(), x.p.pane.is_ext_ready());
    run_quit(&mut x, &actions);
    assert_eq!(x.calls, [Ext::Restore(0), Ext::Restore(0)]);
    assert!(!x.p.pane.take_quit_ready());
    x.reply(2, true, "");
    assert!(x.p.pane.take_quit_ready());
    assert_eq!(q.tab_solo_restored(), [QuitAction::ShutdownAudio]);
}
