//! Python 版 `tests/test_quit_browser.py` の QuitTest と、`test_audio_worker` の ControllerAsyncTest の判断の分。
//! Python 版は Controller の部品を mock にして、呼ばれた順を見ていた。Rust 版は判断を `QuitFlow` に出したので、
//! 返す `QuitAction` の並びで確かめる(Win32 で行う側は、その並びの順に行う)。

use super::*;
use QuitAction::*;

const WARNING: &str = "Helium のミュートが残るかもしれません。アプリの行の M で外せます";

// test_quit_browser.QuitTest.test_warning_waits_5000ms_after_closing_inputs
#[test]
fn quit_warning_waits_5000ms_after_closing_inputs() {
    assert_eq!(SHUTDOWN_WARNING, Duration::from_millis(5000));
    let mut q = QuitFlow::new();
    assert_eq!(q.quit(TabSoloPhase::Idle, true), [ShutdownAudio]);
    q.shutdown_warning(WARNING);
    // 入口を全部閉じてから知らせを出し、5秒トレイを残してから終わる
    assert_eq!(
        q.shutdown_finished(true),
        [
            CloseInputs,
            Notify(WARNING.to_owned()),
            CompleteAfter(Duration::from_millis(5000))
        ]
    );
}

// test_quit_browser.QuitTest.test_no_warning_exits_without_timer
#[test]
fn quit_no_warning_exits_without_timer() {
    let mut q = QuitFlow::new();
    q.quit(TabSoloPhase::Idle, true);
    assert_eq!(q.shutdown_finished(true), [CloseInputs, CompleteNow]);
}

// test_quit_browser.QuitTest.test_repeated_quit_and_input_during_delay
#[test]
fn quit_repeated_quit_and_input_during_delay() {
    let mut q = QuitFlow::new();
    assert_eq!(q.quit(TabSoloPhase::Idle, true), [ShutdownAudio]);
    q.shutdown_warning("warning");
    assert!(q.accepting_input());
    let first = q.shutdown_finished(true);
    assert!(first.contains(&CompleteAfter(SHUTDOWN_WARNING)));
    // 待っている間の、もう一度の終了・結果・入口は、全部捨てる
    assert!(q.quit(TabSoloPhase::Idle, true).is_empty());
    assert!(q.shutdown_finished(true).is_empty());
    assert!(!q.accepting_input());
}

// test_quit_browser.QuitTest.test_warning_logged_once_without_tab_data
#[test]
fn quit_warning_logged_once_on_one_line() {
    let mut q = QuitFlow::new();
    let actions = q.shutdown_warning("Helium のミュートが\r\n残るかもしれません");
    assert_eq!(
        actions,
        [LogWarning(
            "shutdown warning: Helium のミュートが  残るかもしれません".to_owned()
        )]
    );
}

// test_quit_browser.QuitTest.test_failed_direct_restore_keeps_resident_and_retry_has_no_warning
#[test]
fn quit_failed_direct_restore_keeps_resident_and_retry_has_no_warning() {
    let mut q = QuitFlow::new();
    q.quit(TabSoloPhase::Idle, true);
    q.shutdown_warning("warning");
    assert_eq!(
        q.shutdown_finished(false),
        [Notify(NOTE_AUDIO_FAILED.to_owned())]
    );
    assert!(!q.is_quitting());
    assert!(q.accepting_input()); // 入口は閉じていない(常駐を続ける)
    // 頼み直し: 前の警告は出さない(ワーカーが新しく送るものだけ)
    assert_eq!(q.quit(TabSoloPhase::Idle, true), [ShutdownAudio]);
    assert_eq!(q.shutdown_finished(true), [CloseInputs, CompleteNow]);
}

// test_audio_worker.ControllerAsyncTest.test_quit_waits_for_tab_mute_restoration_before_audio_shutdown
#[test]
fn quit_waits_for_tab_mute_restoration_before_audio_shutdown() {
    let mut q = QuitFlow::new();
    assert_eq!(
        q.quit(TabSoloPhase::Active, true),
        [StopTabSoloThenShutdown]
    );
    assert_eq!(q.tab_solo_restored(), [ShutdownAudio]);
}

// test_audio_worker.ControllerAsyncTest.test_quit_while_tab_restore_pending_offline_notifies_and_waits(判断の分)
#[test]
fn quit_while_tab_restore_pending_offline_notifies_and_waits() {
    let mut q = QuitFlow::new();
    assert_eq!(
        q.quit(TabSoloPhase::RestorePending, false),
        [StopTabSoloThenShutdown, Notify(NOTE_TAB_OFFLINE.to_owned())]
    );
    assert!(q.is_quitting());
    // つながって版が分かれば、戻してから終わる(戻しはペインが送る。済んだら後始末へ)
    assert_eq!(q.tab_solo_restored(), [ShutdownAudio]);
}

// test_reconnect_order.ReconnectOrderTest.test_records_only_failure_blocks_exit_and_second_quit_retries(判断の分)
#[test]
fn quit_tab_restore_failure_blocks_exit_and_second_quit_retries() {
    let mut q = QuitFlow::new();
    assert_eq!(
        q.quit(TabSoloPhase::Restoring, true),
        [StopTabSoloThenShutdown]
    );
    assert_eq!(
        q.tab_solo_restore_failed(),
        [Notify(NOTE_TAB_FAILED.to_owned())]
    );
    assert!(!q.is_quitting());
    assert_eq!(
        q.quit(TabSoloPhase::RestorePending, true),
        [StopTabSoloThenShutdown]
    );
    assert_eq!(q.tab_solo_restored(), [ShutdownAudio]);
}

#[test]
fn quit_ignores_tab_events_when_not_quitting() {
    // 終了を頼んでいないときの「タブを戻した・戻せなかった」(ふつうの例外の止め方)では、何もしない
    let mut q = QuitFlow::new();
    assert!(q.tab_solo_restored().is_empty());
    assert!(q.tab_solo_restore_failed().is_empty());
    assert_eq!(
        q.shutdown_pending(),
        [Notify(NOTE_AUDIO_PENDING.to_owned())]
    );
}

#[test]
fn quit_twice_while_waiting_does_not_ask_again() {
    // 結果を待っている間にもう一度「終了」を押しても、後始末を二重に頼まない(タブの戻しも)。
    let mut q = QuitFlow::new();
    assert_eq!(q.quit(TabSoloPhase::Idle, true), [ShutdownAudio]);
    assert!(q.quit(TabSoloPhase::Idle, true).is_empty());
    let mut q = QuitFlow::new();
    assert_eq!(
        q.quit(TabSoloPhase::Active, true),
        [StopTabSoloThenShutdown]
    );
    assert!(q.quit(TabSoloPhase::Restoring, true).is_empty());
}
