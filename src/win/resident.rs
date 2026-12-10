//! 常駐の本体(段階1a-1・1a-3): 見えない制御用の窓・ホットキー・トレイ・メッセージループと、
//! 音声のワーカー・ペインの窓(`pane_window`)を束ねる。
//!
//! 制御用の窓は常駐している間ずっと残り、次のものを受ける。
//! - 2つ目の起動からの命令(`WM_REMOTE`)。受け取ったらすぐ返事をして、中身は自分宛てに積み直してから行う。
//! - ホットキー(`WM_HOTKEY`)とトレイのアイコンの操作。
//! - Explorer が再起動したときの `TaskbarCreated`(トレイを登録し直す)。
//! - タスクバーの上のホイール(`WM_WHEEL`。段階1b、フックのスレッドから)。
//! - 拡張との通信の合図(`WM_BRIDGE`。段階1c-1、通信のスレッドから)。通信の窓口はペインの窓に預け、
//!   届いたタブはペインのタブの行になる(段階1c-2)。見えないトップレベルの窓にしたのは、
//!   メッセージ専用の窓(HWND_MESSAGE)だとこの全体向けの知らせが届かないため。

use std::cell::RefCell;

use otosata::audio_demo::DemoBackend;
use otosata::audio_worker::{AudioService, Backend, COMMAND_TIMEOUT, Factory};
use otosata::bridge::BridgeService;
use otosata::cli::{ACK, EXIT_LOOP_FAILED, EXIT_OK, EXIT_START_FAILED, RemoteCommand};
use otosata::core_audio::CoreAudioBackend;
use otosata::gdi_paint::{colorref, rgb_from_colorref};
use otosata::pane_view::to_hex;
use otosata::quit::{QuitAction, QuitFlow};
use otosata::settings::Settings;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetMessageW, GetSystemMetrics, HICON, IDI_APPLICATION, IMAGE_ICON, KillTimer,
    LR_DEFAULTCOLOR, LR_SHARED, LoadIconW, LoadImageW, MB_ICONWARNING, MB_OK, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow,
    SetTimer, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP,
    WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_NULL, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::instance::{CONTROL_CLASS, WM_REMOTE};
use super::pane_window;
use super::pane_window::QuitSignal;
use super::wheel_hook::WheelHook;
use super::{copy_wide, log, wide};

const HOTKEY_ID: i32 = 1;
const VK_1: u32 = 0x31; // Ctrl+Shift+1(Python 版と同じ。だから両方を同時に動かせない)
/// トレイのアイコンの操作が届く窓メッセージ。
const WM_TRAY: u32 = WM_APP + 2;
/// 受け取った命令を、送り手に返事をしたあとで行うための窓メッセージ。wParam に命令番号。
const WM_DO: u32 = WM_APP + 3;
const TRAY_ID: u32 = 1;
/// キーボードで選んだ(Enter・Space)。windows クレートには名前が無いので、SDK の定義どおりに作る。
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
const MENU_TOGGLE: usize = 1;
const MENU_QUIT: usize = 2;
const MENU_COLOR: usize = 3;
const MENU_COLOR_RESET: usize = 4;
const MENU_KEEP: usize = 5;
const TOOLTIP: &str = "Otosata (Rust)  Ctrl+Shift+1";
/// 音声のワーカーが結果を積んだ合図(結果そのものは載せない)。
const WM_AUDIO: u32 = WM_APP + 4;
/// タスクバーの上でホイールを上に回した(フックのスレッドから)。wParam = x、lParam = y(物理ピクセル)。
const WM_WHEEL: u32 = WM_APP + 5;
/// 拡張との通信のスレッドが、受け取ったものを積んだ合図。
const WM_BRIDGE: u32 = WM_APP + 6;
/// SMTC のワーカーが、読み取り・命令の結果を積んだ合図(段階1e-3)。
const WM_SMTC: u32 = WM_APP + 7;
/// 届いた結果の受け取りと、期限・閉じる条件を見るタイマー(Python 版の見張りと同じ 50ms)。
const TIMER_TICK: usize = 1;
const TICK_MS: u32 = 50;
/// 終わるときの警告を読めるように、トレイを残す間のタイマー(段階2f)。
const TIMER_COMPLETE: usize = 2;

/// 常駐の持ち物。どれも制御用の窓のスレッド(= main のスレッド)だけが触る。
struct State {
    control: HWND,
    /// `RegisterWindowMessageW("TaskbarCreated")` の番号。起動のたびに Windows が決める。
    taskbar_created: u32,
    tray_added: bool,
    hotkey_registered: bool,
    /// 終わり方の判断(段階2f。`src/quit.rs`)。
    quit: QuitFlow,
    /// タスクバーのホイールのフック(入れられなければ None。ホットキーとトレイは使える)。
    wheel: Option<WheelHook>,
    /// 設定(`data\settings.json`)。トレイから変えたら、その場で書く。
    settings: Settings,
    /// 色を選ぶ画面の「作成した色」の16個(常駐している間だけ覚える)。
    custom_colors: [COLORREF; 16],
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// STATE を借りて f を呼ぶ。借りている間に Windows の API を呼ばないこと(学習ノート03: 呼び返しで二重に借りる)。
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

/// 常駐を始め、終わるまで戻らない。戻り値は終了コード。
pub fn run(demo: bool, settings: Settings) -> u8 {
    let control = match create_windows(demo, settings.bar_color.clone()) {
        Ok(control) => control,
        Err(e) => {
            log::warn(&format!("start failed: create windows: {e}"));
            return EXIT_START_FAILED;
        }
    };
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    pane_window::set_group_open(settings.group_open);
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            control,
            taskbar_created,
            tray_added: false,
            hotkey_registered: false,
            quit: QuitFlow::new(),
            wheel: None,
            settings,
            custom_colors: [COLORREF(0x00FF_FFFF); 16],
        })
    });

    // ホットキーが取れなければ止まる。Python 版の常駐が動いているときもここで気づく
    // (ミューテックスの名前が違うので、二重起動の防止では Python 版を見つけられない)。
    let mods = MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT;
    if let Err(e) = unsafe { RegisterHotKey(Some(control), HOTKEY_ID, mods, VK_1) } {
        log::warn(&format!("start failed: RegisterHotKey: {e}"));
        let text = wide(&format!(
            "Ctrl+Shift+1 を登録できませんでした({e})。\n\n\
             Python 版の Otosata など、ほかのアプリが使っている可能性があります。\n\
             Rust 版の Otosata は起動しません。"
        ));
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(text.as_ptr()),
                w!("Otosata (Rust)"),
                MB_OK | MB_ICONWARNING,
            );
            let _ = DestroyWindow(control);
        }
        pane_window::destroy();
        drain_messages();
        STATE.with(|s| s.borrow_mut().take());
        return EXIT_START_FAILED;
    }
    with_state(|s| s.hotkey_registered = true);
    // 音声のワーカーは、ホットキーが取れてから始める(Python 版と同時に動いているときは、音量に触る前に止まる)。
    if let Err(e) = pane_window::start_audio() {
        log::warn(&format!("start failed: audio thread: {e}"));
        release();
        unsafe {
            let _ = DestroyWindow(control);
        }
        pane_window::destroy();
        drain_messages();
        STATE.with(|s| s.borrow_mut().take());
        return EXIT_START_FAILED;
    }
    unsafe {
        SetTimer(Some(control), TIMER_TICK, TICK_MS, None);
    }
    add_tray(control);
    let wheel = WheelHook::start(control, WM_WHEEL);
    let wheel_ok = wheel.is_ok();
    match wheel {
        Ok(hook) => {
            with_state(|s| s.wheel = Some(hook));
        }
        Err(e) => log::warn(&format!("wheel hook failed: {e}")),
    }
    let bridge_ok = start_bridge(control);
    let smtc_ok = !demo && start_smtc(control);
    log::info(&format!(
        "start hotkey_ok=true wheel_hook={wheel_ok} bridge={bridge_ok} smtc={smtc_ok} demo={demo} control={:?}",
        control.0
    ));

    let code = message_loop();
    release(); // ループがエラーで抜けたときも、トレイとホットキーを外す
    STATE.with(|s| s.borrow_mut().take());
    log::info(&format!("exit code={code}"));
    code
}

fn create_windows(demo: bool, bar_color: Option<String>) -> windows::core::Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(control_proc),
            hInstance: instance,
            lpszClassName: CONTROL_CLASS,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        // 見えない(WS_VISIBLE を付けない)トップレベルの窓。タスクバーにも Alt+Tab にも出さない。
        let control = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CONTROL_CLASS,
            w!("Otosata (Rust) control"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;
        let audio = AudioService::new(audio_factory(demo), COMMAND_TIMEOUT, notify_to(control));
        if let Err(e) = pane_window::create(instance, audio, bar_color) {
            let _ = DestroyWindow(control);
            return Err(e);
        }
        Ok(control)
    }
}

/// Backend を作る関数。中身はワーカーのスレッドで呼ばれる(COM の初期化もそこで)。
fn audio_factory(demo: bool) -> Factory {
    if demo {
        Box::new(|| Ok(Box::new(DemoBackend::new()) as Box<dyn Backend>))
    } else {
        Box::new(|| CoreAudioBackend::new().map(|b| Box::new(b) as Box<dyn Backend>))
    }
}

/// ワーカーのスレッドから呼ばれる合図。制御用の窓へ `WM_AUDIO` を積むだけ(結果は載せない)。
/// HWND はスレッドをまたげない型なので、数として持ち出して、向こうで HWND に戻す。
fn notify_to(control: HWND) -> impl Fn() + Send + Sync + 'static {
    let raw = control.0 as usize;
    move || unsafe {
        let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_AUDIO, WPARAM(0), LPARAM(0));
    }
}

/// GetMessageW は 3通りを返す: 正 = メッセージ、0 = WM_QUIT、-1 = エラー。
/// `.as_bool()` だと -1 も真になって、エラーのまま回り続ける(Codex の指摘、12/05)。
fn message_loop() -> u8 {
    let mut msg = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
            -1 => {
                let e = windows::core::Error::from_thread();
                log::warn(&format!("GetMessageW failed: {e}"));
                return EXIT_LOOP_FAILED;
            }
            0 => return EXIT_OK,
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
}

/// 起動に失敗して窓を壊したあと、残っているメッセージ(WM_DESTROY が積んだ WM_QUIT など)を捨てる。
fn drain_messages() {
    use windows::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
    let mut msg = MSG::default();
    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {}
}

unsafe extern "system" fn control_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = with_state(|s| s.taskbar_created).unwrap_or(0);
    match msg {
        WM_REMOTE => {
            // 送り手は返事を待っている。ここでは受け取るだけにして、中身は自分宛てに積み直す。
            let Some(cmd) = RemoteCommand::from_code(wparam.0) else {
                log::warn(&format!("remote: unknown command {}", wparam.0));
                return LRESULT(0);
            };
            log::info(&format!("remote: {cmd:?}"));
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_DO, wparam, LPARAM(0));
            }
            return LRESULT(ACK as isize);
        }
        WM_DO => match RemoteCommand::from_code(wparam.0) {
            Some(RemoteCommand::ToggleMouse) => toggle(false),
            Some(RemoteCommand::Quit) => quit(),
            None => {}
        },
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => toggle(true),
        WM_AUDIO => on_tick(),
        WM_WHEEL => on_wheel(wparam.0 as isize as i32, lparam.0 as i32),
        WM_BRIDGE => on_bridge(),
        WM_SMTC => pane_window::on_smtc(),
        WM_TIMER if wparam.0 == TIMER_COMPLETE => complete_quit(),
        WM_TIMER if wparam.0 == TIMER_TICK => {
            on_tick();
            on_bridge(); // 命令の期限も 50ms ごとに見る
            pane_window::on_smtc();
        }
        WM_TRAY => on_tray(hwnd, wparam, lparam),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        m if m != 0 && m == taskbar_created => {
            // Explorer が作り直された。前のアイコンは消えているので、もう一度足す。
            log::info("TaskbarCreated: add tray again");
            with_state(|s| s.tray_added = false);
            add_tray(hwnd);
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

/// 開閉。`key` は、ホットキー・トレイ(前面に出てキーを受ける)か、コマンド(マウスの形)か。
fn toggle(key: bool) {
    if !with_state(|s| s.quit.accepting_input()).unwrap_or(false) {
        return;
    }
    log::info(&format!("toggle by={}", if key { "Key" } else { "Mouse" }));
    if key {
        pane_window::toggle_hotkey();
    } else {
        pane_window::toggle_mouse();
    }
}

/// 拡張との通信の待ち受けを始める(127.0.0.1:47613)。口が使われていれば(Python 版が動いているなど)、
/// 通信なしで常駐を続ける。
fn start_bridge(control: HWND) -> bool {
    let raw = control.0 as usize;
    let mut bridge = BridgeService::new(otosata::bridge::PORT, move || unsafe {
        let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_BRIDGE, WPARAM(0), LPARAM(0));
    });
    match bridge.start() {
        Ok(()) => {
            // 自動で捨てない守りの設定を、つないだら最初に送る(Python 版と同じ。拡張の既定も同じ値)。
            if let Some((keep, minutes)) =
                with_state(|s| (s.settings.keep_played, s.settings.release_minutes))
            {
                bridge.set_config(keep, minutes, false);
            }
            pane_window::set_bridge(bridge);
            true
        }
        Err(e) => {
            log::warn(&format!("bridge: listen failed: {e}"));
            false
        }
    }
}

/// SMTC のワーカーを始める(WinRT の初期化はワーカーのスレッドの中で)。始められなくても常駐は続ける。
fn start_smtc(control: HWND) -> bool {
    let raw = control.0 as usize;
    let notify = move || unsafe {
        let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_SMTC, WPARAM(0), LPARAM(0));
    };
    match otosata::smtc::SmtcService::start(
        otosata::smtc_winrt::factory,
        otosata::smtc::POLL,
        notify,
    ) {
        Ok(smtc) => {
            pane_window::set_smtc(smtc);
            true
        }
        Err(e) => {
            log::warn(&format!("smtc: start failed: {e}"));
            false
        }
    }
}

/// 通信の合図と 50ms のタイマー。届いたものはペインの窓がタブの行にする(段階1c-2)。
fn on_bridge() {
    pane_window::on_bridge();
    check_tab_quit(); // 終了の前のタブの戻しの返事が来たかもしれない
}

/// タスクバーの上のホイール: 閉じていれば、そのモニタにマウスの形で開く。開いていれば何もしない(Python 版の
/// `open_from_wheel`)。
fn on_wheel(x: i32, y: i32) {
    if !with_state(|s| s.quit.accepting_input()).unwrap_or(false) {
        return;
    }
    log::info(&format!("wheel at ({x},{y})"));
    pane_window::open_from_wheel(x, y);
}

/// 音声の合図と 50ms のタイマー。終了の後始末の結果・警告が届いたら、終わり方を進める(段階2f)。
fn on_tick() {
    for signal in pane_window::on_tick() {
        let actions = with_state(|s| match signal {
            QuitSignal::Finished(ok) => {
                log::info(&format!("audio shutdown finished ok={ok}"));
                if s.quit.is_quitting() {
                    s.quit.shutdown_finished(ok)
                } else {
                    Vec::new()
                }
            }
            QuitSignal::Pending if s.quit.is_quitting() => s.quit.shutdown_pending(),
            QuitSignal::Pending => Vec::new(),
            QuitSignal::Warning(w) => s.quit.shutdown_warning(&w),
        })
        .unwrap_or_default();
        run_quit(actions);
    }
    check_tab_quit();
}

/// 終了の前のタブの戻しが済んだ・失敗したら、終わり方を進める(拡張の返事のあとにも呼ぶ)。
fn check_tab_quit() {
    let (ready, failed) = pane_window::take_tab_quit();
    if let Some(error) = failed {
        log::warn(&format!("tab solo restore failed: {error}"));
        let actions = with_state(|s| s.quit.tab_solo_restore_failed()).unwrap_or_default();
        run_quit(actions);
    }
    if ready {
        let actions = with_state(|s| s.quit.tab_solo_restored()).unwrap_or_default();
        run_quit(actions);
    }
}

/// 終わり方の判断(`QuitFlow`)が返したことを、順に行う。借用を外してから呼ぶこと。
fn run_quit(actions: Vec<QuitAction>) {
    for action in actions {
        match action {
            QuitAction::StopTabSoloThenShutdown => pane_window::stop_tab_solo_for_quit(),
            QuitAction::ShutdownAudio => pane_window::shutdown_audio(),
            QuitAction::Notify(text) => show_balloon(&text),
            QuitAction::LogWarning(text) => log::warn(&text),
            QuitAction::CloseInputs => close_inputs(),
            QuitAction::CompleteNow => complete_quit(),
            QuitAction::CompleteAfter(d) => {
                if let Some(control) = with_state(|s| s.control) {
                    unsafe {
                        let _ = SetTimer(Some(control), TIMER_COMPLETE, d.as_millis() as u32, None);
                    }
                }
            }
        }
    }
}

/// トレイから知らせを出す。
fn show_balloon(text: &str) {
    let Some(control) = with_state(|s| s.control) else {
        return;
    };
    let mut nid = tray_data(control);
    nid.uFlags = NIF_INFO;
    copy_wide(&mut nid.szInfoTitle, "Otosata (Rust)");
    copy_wide(&mut nid.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// トレイのアイコンの操作(NOTIFYICON_VERSION_4 の形: lParam の下位16ビットが出来事、wParam が位置)。
fn on_tray(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    let event = (lparam.0 & 0xFFFF) as u32;
    match event {
        // 左クリック・キーボードで選んだ: 開閉(Python 版の _tray_activated と同じ)
        NIN_SELECT | NIN_KEYSELECT => toggle(true),
        WM_CONTEXTMENU => {
            let x = (wparam.0 & 0xFFFF) as i16 as i32;
            let y = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            show_menu(hwnd, POINT { x, y });
        }
        _ => {}
    }
}

fn show_menu(hwnd: HWND, at: POINT) {
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, MENU_TOGGLE, w!("開く / 閉じる"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_COLOR, w!("音量バーの色を変える…"));
        // 既定の色のときは「戻す」を押せない形にする。
        let custom = with_state(|s| s.settings.bar_color.is_some()).unwrap_or(false);
        let reset_flags = if custom {
            MF_STRING
        } else {
            MF_STRING | MF_GRAYED
        };
        let _ = AppendMenuW(
            menu,
            reset_flags,
            MENU_COLOR_RESET,
            w!("音量バーの色を既定に戻す"),
        );
        // 自動で捨てない守り(SPEC §5)。オンのときはチェックを付ける。
        let keep = with_state(|s| s.settings.keep_played).unwrap_or(true);
        let keep_flags = if keep {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let _ = AppendMenuW(
            menu,
            keep_flags,
            MENU_KEEP,
            w!("再生したタブを自動で捨てさせない"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("終了"));
        // 自分の窓を前面にしておかないと、メニューの外を押してもメニューが閉じない(Win32 の決まり)。
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    };
    match chosen {
        MENU_TOGGLE => toggle(true),
        MENU_COLOR => pick_bar_color(hwnd),
        MENU_COLOR_RESET => set_bar_color(None),
        MENU_KEEP => toggle_keep_played(),
        MENU_QUIT => quit(),
        _ => {}
    }
}

/// 色を選ぶ画面(Windows の標準)を出して、選んだ色を音量バーの色にする(Python 版の `pick_bar_color`)。
/// 画面は閉じるまで戻らない(その間も、画面の中のメッセージループが合図とタイマーを回す)。
/// だから、何も借りていないここで呼ぶ。
fn pick_bar_color(owner: HWND) {
    if !with_state(|s| s.quit.accepting_input()).unwrap_or(false) {
        return;
    }
    let mut custom = with_state(|s| s.custom_colors).unwrap_or([COLORREF(0x00FF_FFFF); 16]);
    let mut cc = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: colorref(pane_window::current_bar_color()),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
        ..Default::default()
    };
    let ok = unsafe { ChooseColorW(&mut cc) }.as_bool();
    with_state(|s| s.custom_colors = custom);
    if ok {
        // Win32 の色は 0x00BBGGRR。設定の #rrggbb に直す。
        set_bar_color(Some(to_hex(rgb_from_colorref(cc.rgbResult))));
    }
}

/// 「再生したタブを自動で捨てさせない」を切り替えて、設定に書き、拡張へ送る(Python 版の `set_keep_played`)。
/// オフにすると、拡張は付けていた守りを全部外す。
fn toggle_keep_played() {
    if !with_state(|s| s.quit.accepting_input()).unwrap_or(false) {
        return;
    }
    let Some((keep, minutes, saved)) = with_state(|s| {
        s.settings.keep_played = !s.settings.keep_played;
        (
            s.settings.keep_played,
            s.settings.release_minutes,
            s.settings.save(),
        )
    }) else {
        return;
    };
    if !saved {
        log::warn("settings save failed (keep_played)");
    }
    log::info(&format!("keep_played={keep}"));
    pane_window::send_keep_config(keep, minutes);
}

/// 「鳴っていない」組を開いた/畳んだ状態を設定に書く(Python 版の `_on_group_toggled`)。
pub fn remember_group_open(open: bool) {
    let saved = with_state(|s| {
        s.settings.group_open = open;
        s.settings.save()
    });
    if saved == Some(false) {
        log::warn("settings save failed (group_open)");
    }
}

/// 音量バーの色を変えて、設定に書く(None なら既定に戻す)。
fn set_bar_color(color: Option<String>) {
    if !with_state(|s| s.quit.accepting_input()).unwrap_or(false) {
        return;
    }
    log::info(&format!("bar color {color:?}"));
    let saved = with_state(|s| {
        s.settings.bar_color = color.clone();
        s.settings.save()
    });
    if saved == Some(false) {
        let path = with_state(|s| s.settings.path.clone());
        log::warn(&format!("settings save failed: {path:?}"));
    }
    pane_window::set_bar_color(color);
}

fn add_tray(hwnd: HWND) {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = app_icon();
    copy_wide(&mut nid.szTip, TOOLTIP);
    let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
    if added {
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
        }
    } else {
        // ログオン直後で Explorer がまだ無いときなど。TaskbarCreated が来たら足し直す。
        log::warn("tray: NIM_ADD failed (will retry on TaskbarCreated)");
    }
    with_state(|s| s.tray_added = added);
}

/// exe に入れたアイコン(`assets/otosata.rc` の 1 番)を、トレイの大きさで読む。
/// LR_SHARED: Windows が持ち主になる(こちらで DestroyIcon しない)。読めなければ Windows の既定の絵。
fn app_icon() -> HICON {
    unsafe {
        let loaded = GetModuleHandleW(None).ok().and_then(|module| {
            LoadImageW(
                Some(module.into()),
                // MAKEINTRESOURCE(1): 番号を「場所」の形で渡す(指す先は無い)
                PCWSTR(std::ptr::without_provenance(1)),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR | LR_SHARED,
            )
            .ok()
        });
        match loaded {
            Some(h) => HICON(h.0),
            None => {
                log::warn("tray: app icon not found; use the default");
                LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
            }
        }
    }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        ..Default::default()
    }
}

/// 終了の頼み(段階2f)。タブの例外の途中ならタブのミュートを戻してから、音声のワーカーに後始末を頼む
/// (ソロを解いてから COM を閉じる)。「解放した」の知らせ(`on_tick`)が来てから終わり始める。
/// それまでメッセージループを止めない。判断は `QuitFlow`(`src/quit.rs`)。
fn quit() {
    let (phase, ready) = pane_window::tab_quit_state();
    let actions = with_state(|s| s.quit.quit(phase, ready)).unwrap_or_default();
    if !actions.is_empty() {
        log::info(&format!("quit tab_solo={phase:?}"));
    }
    run_quit(actions);
}

/// 入口を閉じる: ペインを捨て、ホイールのフック・SMTC・通信・ホットキーを止める。トレイは残す(知らせを読めるように)。
fn close_inputs() {
    if let Some(control) = with_state(|s| s.control) {
        unsafe {
            let _ = KillTimer(Some(control), TIMER_TICK);
        }
    }
    pane_window::destroy();
    release_inputs();
}

/// トレイを消して、メッセージループを終える。
fn complete_quit() {
    let Some(control) = with_state(|s| s.control) else {
        return;
    };
    release();
    unsafe {
        let _ = KillTimer(Some(control), TIMER_COMPLETE);
        let _ = DestroyWindow(control); // WM_DESTROY → PostQuitMessage → ループが 0 で終わる
    }
}

/// トレイのアイコンとホットキーとホイールのフックを外す。2回呼んでもよい。
fn release() {
    release_inputs();
    let Some((control, tray)) = with_state(|s| (s.control, s.tray_added)) else {
        return;
    };
    if tray {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &tray_data(control));
        }
    }
    with_state(|s| s.tray_added = false);
}

/// 入口(ホイールのフック・SMTC・通信・ホットキー)を止める。トレイは残す。2回呼んでもよい。
fn release_inputs() {
    // フックのスレッドは、借用を外してから止める(終わるのを待つので)。
    if let Some(hook) = with_state(|s| s.wheel.take()).flatten() {
        hook.stop();
    }
    if let Some(mut smtc) = pane_window::take_smtc() {
        smtc.stop();
    }
    if let Some(mut bridge) = pane_window::take_bridge() {
        bridge.stop();
    }
    let Some((control, tray, hotkey)) =
        with_state(|s| (s.control, s.tray_added, s.hotkey_registered))
    else {
        return;
    };
    let _ = tray; // トレイは release で消す
    if hotkey {
        unsafe {
            let _ = UnregisterHotKey(Some(control), HOTKEY_ID);
        }
    }
    with_state(|s| s.hotkey_registered = false);
}
