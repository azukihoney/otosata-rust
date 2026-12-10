//! ペインの窓(段階1a-3)。Win32 のメッセージを `Pane`(lib の状態機械)への入力に変え、
//! 返ってきた `Effect` を Win32 で行い、`pane_view` の「描くものの一覧」を GDI で描く。
//!
//! 持ち物(`Ui`)は main のスレッドの thread_local に置く。借りている間は、こちらの窓へ
//! メッセージを送り返しうる Win32(SetWindowPos・SetForegroundWindow・SetCapture など)を呼ばない。
//! 状態を変えて `Effect` を受け取る → 借用を外す → Win32 を呼ぶ、の順にする(学習ノート03)。
//!
//! 段階1a-4: 名前の上にカーソルを置くと、切れていない名前をツールチップで出す(SPEC §4 sol#17)。
//!
//! 段階1c-2: 拡張との通信の窓口(`BridgeService`)もここで預かる。届いたタブをペインへ渡し、ペインが積んだ
//! タブへの命令(`TabCommand`)を、`run_effects` のたびに拡張へ送る。

use std::cell::RefCell;
use std::time::Instant;

use otosata::audio_worker::{AudioEvent, AudioService};
use otosata::bridge::{BridgeEvent, BridgeService};
use otosata::gdi_paint::{Fonts, paint_list};
use otosata::geometry::{Rect, pane_rect};
use otosata::pane::tab_solo::{Next, TabSoloPhase};
use otosata::pane::tabs::TabOp;
use otosata::pane::{Effect, Key, Mode, Pane};
use otosata::pane_view::{
    self, Draw, Hit, Layout, Palette, ROW_H, dirty_rects, hit_test, layout, row_at, slider_value,
    touches, viewport_logical,
};
use otosata::smtc::{SmtcEvent, SmtcService};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateRectRgn, DeleteDC,
    DeleteObject, EndPaint, GetMonitorInfoW, HMONITOR, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, MonitorFromWindow, PAINTSTRUCT, SRCCOPY, ScreenToClient,
    SelectObject, SetWindowRgn,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Controls::{
    ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, TOOLTIPS_CLASSW, TTF_SUBCLASS,
    TTM_ADDTOOLW, TTM_NEWTOOLRECTW, TTM_POP, TTM_SETMAXTIPWIDTH, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP,
    TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::{HIMC, ImmAssociateContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetCursorPos, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW,
    MA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WA_INACTIVE, WINDOW_STYLE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_DPICHANGED, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, PWSTR, w};

use super::log;

const CLASS: PCWSTR = w!("OtosataRust.Pane");
/// 滑りの途中だけ回すタイマー(約 60 回/秒)。
const TIMER_ANIM: usize = 1;
const ANIM_MS: u32 = 15;
/// ホイール1目盛りでスクロールする量(論理ピクセル。行の半分)。
const WHEEL_SCROLL: i32 = ROW_H / 2;
/// カーソルが窓から出た(TrackMouseEvent で頼んだ知らせ)。windows クレートには名前が無いので、SDK の値で作る。
const WM_MOUSELEAVE: u32 = 0x02A3;

/// 板の寸法と位置(w, h, dpi, offset_x)。これが変わったら全部を描き直す。
type Frame = (i32, i32, u32, i32);

/// ペインの窓の持ち物。
struct Ui {
    hwnd: HWND,
    pane: Pane,
    audio: AudioService,
    dpi: u32,
    /// 板の大きさ(物理ピクセル)。
    w: i32,
    h: i32,
    fonts: Fonts,
    colors: Palette,
    bar_color: Option<String>,
    /// いま板を左へずらして描いている量(滑りの途中は負)。
    offset_x: i32,
    /// WM_MOUSELEAVE を頼んであるか。
    tracking: bool,
    /// 名前を出すツールチップ(作れなければ None。無くてもペインは動く)。
    tip: Option<HWND>,
    /// いまツールチップを向けている行と、その名前の位置(窓の中の座標)。
    tip_at: Option<(usize, Rect)>,
    /// タスクバーのホイールで開くとき、そのモニタを決める点(物理ピクセル)。
    open_at: Option<POINT>,
    /// 拡張との通信(待ち受けられなければ None。タブの行が出ない)。
    bridge: Option<BridgeService>,
    /// SMTC のワーカー(始められなければ None。アプリの行に再生バーが出ない)。
    smtc: Option<SmtcService>,
    /// 最後に描き直しを頼んだときの「描くものの一覧」と、そのときの板の寸法
    /// (w, h, dpi, offset_x)。次の描き直しで比べて、変わった所だけを描く。None なら全部を描く。
    shown: Option<(Vec<Draw>, Frame)>,
    /// いま窓の形に切ってある幅と高さ(同じなら切り直さない)。切るのに成功したときだけ覚える
    /// (失敗したら次の描き直しでやり直す。Astra の査読 12/08)。
    region: Option<(i32, i32)>,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.borrow_mut().as_mut().map(f))
}

/// ペインの窓を作る(まだ出さない)。音声の窓口はここで預かる。
pub fn create(
    instance: HINSTANCE,
    audio: AudioService,
    bar_color: Option<String>,
) -> windows::core::Result<HWND> {
    let hwnd = unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("Otosata"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?
    };
    // ペインには文字を打つ場所が無いので、IME を外す。外さないと、日本語入力が「あ」のとき
    // M や S のキーが変換の小窓(左上)へ吸われて、ペインに VK_M などが届かない
    // (WM_KEYDOWN が VK_PROCESSKEY になる)。Python 版は Qt が入力欄でない窓の IME を外していた。
    unsafe {
        let _ = ImmAssociateContext(hwnd, HIMC::default());
    }
    let tip = create_tooltip(instance, hwnd);
    let dpi = 96;
    UI.with(|u| {
        *u.borrow_mut() = Some(Ui {
            hwnd,
            pane: Pane::new(),
            audio,
            dpi,
            w: 0,
            h: 0,
            fonts: Fonts::new(dpi),
            colors: pane_view::palette(is_dark(), bar_color.as_deref()),
            bar_color,
            offset_x: 0,
            tracking: false,
            tip,
            tip_at: None,
            open_at: None,
            shown: None,
            region: None,
            bridge: None,
            smtc: None,
        })
    });
    Ok(hwnd)
}

/// 名前のツールチップを作り、ペインの窓に「道具」を1つ登録する。位置と文はカーソルの動きに合わせて変える。
/// TTF_SUBCLASS: ツールチップがペインの窓のマウスの知らせを横から見て、出す・隠すを自分でする。
/// TTS_ALWAYSTIP: マウスで開いたペインは前面にならないので、前面でなくても出す。
fn create_tooltip(instance: HINSTANCE, owner: HWND) -> Option<HWND> {
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_WIN95_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
        let tip = match CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            PCWSTR::null(),
            WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
            0,
            0,
            0,
            0,
            Some(owner),
            None,
            Some(instance),
            None,
        ) {
            Ok(tip) => tip,
            Err(e) => {
                log::warn(&format!("tooltip: create failed: {e}"));
                return None;
            }
        };
        let mut empty = [0u16];
        let mut ti = tool_info(owner);
        ti.uFlags = TTF_SUBCLASS;
        ti.lpszText = PWSTR(empty.as_mut_ptr());
        // 文は登録のときに写し取られるので、empty はこの関数の中だけ生きていればよい。
        let added = SendMessageW(
            tip,
            TTM_ADDTOOLW,
            None,
            Some(LPARAM(&ti as *const _ as isize)),
        );
        if added.0 == 0 {
            log::warn("tooltip: TTM_ADDTOOLW failed");
            let _ = DestroyWindow(tip);
            return None;
        }
        // 長い名前は折り返す(幅は物理ピクセル。ペインの幅ほど)。
        SendMessageW(tip, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(400)));
        Some(tip)
    }
}

fn tool_info(owner: HWND) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: size_of::<TTTOOLINFOW>() as u32,
        hwnd: owner,
        uId: 1,
        ..Default::default()
    }
}

/// カーソルの下の名前に合わせて、ツールチップの位置と文を変える(借用を外してから呼ぶ)。
/// 名前の上でなければ、位置を空にして出さない。
fn update_tooltip(tip: HWND, owner: HWND, at: Option<Rect>, text: &str) {
    let mut ti = tool_info(owner);
    if let Some(r) = at {
        ti.rect = RECT {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
    }
    let mut wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        SendMessageW(tip, TTM_POP, None, None);
        SendMessageW(
            tip,
            TTM_NEWTOOLRECTW,
            None,
            Some(LPARAM(&ti as *const _ as isize)),
        );
        ti.lpszText = PWSTR(wide.as_mut_ptr());
        SendMessageW(
            tip,
            TTM_UPDATETIPTEXTW,
            None,
            Some(LPARAM(&ti as *const _ as isize)),
        );
    }
}

/// 音声のワーカーを始める。
pub fn start_audio() -> std::io::Result<()> {
    with_ui(|u| u.audio.start()).unwrap_or(Ok(()))
}

/// ホットキー・トレイから。
pub fn toggle_hotkey() {
    let now = Instant::now();
    let effects = with_ui(|u| u.pane.toggle_hotkey(&mut u.audio, now)).unwrap_or_default();
    run_effects(effects);
}

/// `--toggle`・2回目の起動から。
pub fn toggle_mouse() {
    let now = Instant::now();
    let effects = with_ui(|u| u.pane.toggle_mouse(&mut u.audio, now)).unwrap_or_default();
    run_effects(effects);
}

/// タスクバーの上のホイールから(段階1b)。閉じていれば、回した場所のモニタにマウスの形で開く。
/// 開いている(滑り込みの途中を含む)なら何もしない。
pub fn open_from_wheel(x: i32, y: i32) {
    let now = Instant::now();
    let effects = with_ui(|u| {
        if u.pane.is_open() {
            return Vec::new();
        }
        u.open_at = Some(POINT { x, y });
        u.pane.open(Mode::Mouse, &mut u.audio, now)
    })
    .unwrap_or_default();
    run_effects(effects);
}

/// 音声の合図と、50ms ごとのタイマーから。届いた結果を受け取り、時間で起きることを進める。
/// 終了の後始末の結果が届いていれば、それを返す。
pub fn on_tick() -> Vec<QuitSignal> {
    let now = Instant::now();
    let inside = cursor_inside();
    let (effects, signals) = with_ui(|u| {
        let mut effects = Vec::new();
        let mut signals = Vec::new();
        u.audio.tick_background(now);
        for event in u.audio.pump() {
            match event {
                // 閉じていても上の段の文は直しておく(開いたときに古い文を見せない)。行は開いているときだけ。
                AudioEvent::Changed => effects.extend(u.pane.audio_changed(&mut u.audio)),
                AudioEvent::Command { id, status, error } => {
                    if !error.is_empty() {
                        log::info(&format!("audio command {id} {status:?}: {error}"));
                    }
                    effects.extend(u.pane.command_result(id, status, &error, &mut u.audio, now));
                }
                AudioEvent::ShutdownFinished(ok) => signals.push(QuitSignal::Finished(ok)),
                AudioEvent::ShutdownPending => {
                    log::info("audio shutdown pending");
                    signals.push(QuitSignal::Pending);
                }
                AudioEvent::ShutdownWarning(w) => signals.push(QuitSignal::Warning(w)),
                AudioEvent::Log(line) => log::info(&line),
                _ => {}
            }
        }
        if u.pane.is_visible() {
            effects.extend(u.pane.tick(now, inside, &mut u.audio));
        }
        (effects, signals)
    })
    .unwrap_or_default();
    run_effects(effects);
    signals
}

/// 終了に関わる、音声のワーカーからの知らせ(段階2f)。
#[derive(Debug)]
pub enum QuitSignal {
    /// 後始末の結果(true なら終わってよい)。
    Finished(bool),
    /// 後始末が期限を過ぎた(待ち続ける)。
    Pending,
    /// 終わるときの警告(戻せないかもしれないアプリ)。
    Warning(String),
}

/// タブの例外の段階と、拡張と版までそろっているか(終了の判断に使う。段階2f)。
pub fn tab_quit_state() -> (TabSoloPhase, bool) {
    with_ui(|u| (u.pane.tab_solo_phase(), u.pane.is_ext_ready()))
        .unwrap_or((TabSoloPhase::Idle, false))
}

/// 終了の前に、タブの例外を止めてタブのミュートを戻す(戻し終えたら `take_tab_quit` が知らせる)。
pub fn stop_tab_solo_for_quit() {
    with_ui(|u| u.pane.stop_tab_solo(Some(Next::Quit)));
    run_effects(Vec::new());
}

/// 終了の前のタブの戻しが済んだか(true)・失敗したか(Some(理由))。取り出したら消える。
pub fn take_tab_quit() -> (bool, Option<String>) {
    with_ui(|u| (u.pane.take_quit_ready(), u.pane.take_tab_solo_failure())).unwrap_or_default()
}

/// 終了: ペインを隠し、音声の後始末を頼む。結果は `on_tick` が返す。
pub fn shutdown_audio() {
    let hwnd = with_ui(|u| {
        u.audio.shutdown();
        u.hwnd
    });
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub fn destroy() {
    let hwnd = with_ui(|u| u.hwnd);
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    // フォント・音声の窓口もここで捨てる(フォントは Drop で返る)。
    UI.with(|u| u.borrow_mut().take());
}

/// 音量バーの色を変える(None なら明暗のテーマの既定色)。メーターの点いた棒も同じ色。
pub fn set_bar_color(color: Option<String>) {
    let dark = is_dark();
    let hwnd = with_ui(|u| {
        u.bar_color = color;
        u.colors = pane_view::palette(dark, u.bar_color.as_deref());
        u.hwnd
    });
    if let Some(hwnd) = hwnd {
        redraw(hwnd);
    }
}

/// 色を選ぶ画面の最初の色: 設定した色か、いまのテーマの既定色。
pub fn current_bar_color() -> u32 {
    let dark = is_dark();
    with_ui(|u| pane_view::palette(dark, u.bar_color.as_deref()).acc)
        .unwrap_or(pane_view::LIGHT.acc)
}

/// 自動で捨てない守りの設定を拡張へ送る(つながっていなければ、次につないだときに送られる)。
pub fn send_keep_config(keep_played: bool, release_minutes: i64) {
    with_ui(|u| {
        if let Some(b) = u.bridge.as_mut() {
            b.set_config(keep_played, release_minutes, false);
        }
    });
}

/// Enter: その行のアプリの一番前の窓を前に出す。ペインはホットキーで前面にいるので、前面を譲れる。
fn bring_to_front(index: usize) {
    let exe = with_ui(|u| u.pane.rows.get(index).map(|r| r.exe.clone()))
        .flatten()
        .unwrap_or_default();
    let ok = super::foreground::bring_exe_to_front(&exe);
    log::info(&format!("bring to front ok={ok}"));
    let now = Instant::now();
    let effects = with_ui(|u| u.pane.front_result(index, ok, now)).unwrap_or_default();
    run_effects(effects);
}

/// 「Windows のサウンド設定を開く」(出力先の一覧の最後の行。非公開の切り替えが壊れたときの逃げ道)。
fn open_sound_settings() {
    let url = windows::core::HSTRING::from(otosata::pane::SOUND_SETTINGS_URL);
    // 32 以下は失敗(ShellExecuteW の古い決まり)。開けなくても常駐は続ける。
    let code = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &url,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    log::info(&format!("open sound settings ok={}", code.0 as isize > 32));
}

/// 最後に開いた/畳んだ「鳴っていない」組の状態(設定から、起動時に)。
pub fn set_group_open(open: bool) {
    with_ui(|u| u.pane.set_remember_group_open(open));
}

/// SMTC のワーカーを預かる(段階1e-3)。アプリの行に再生バーを出すようになる。
pub fn set_smtc(smtc: SmtcService) {
    with_ui(|u| {
        u.pane.set_media_enabled(true);
        u.smtc = Some(smtc);
    });
}

/// 終わるとき: SMTC のワーカーを返す(止めるのは呼んだ側。借りたまま止めない)。
pub fn take_smtc() -> Option<SmtcService> {
    with_ui(|u| u.smtc.take()).flatten()
}

/// SMTC の合図と 50ms のタイマーから。読み取りをペインへ渡し、命令の結果で表示を直す。
pub fn on_smtc() {
    let now = Instant::now();
    let effects = with_ui(|u| {
        let Some(smtc) = u.smtc.as_mut() else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        for e in smtc.pump() {
            match e {
                SmtcEvent::Media(media) => effects.extend(u.pane.set_media(media, now)),
                SmtcEvent::Result { id, ok, error } => {
                    if !ok {
                        log::info(&format!("smtc: command {id} failed: {error}"));
                    }
                    effects.extend(u.pane.tab_result(id, ok, &error, now));
                }
            }
        }
        effects
    })
    .unwrap_or_default();
    run_effects(effects);
}

/// 拡張との通信を預かる(待ち受けを始めたもの)。ペインはタブの行と接続の表示を出すようになる。
pub fn set_bridge(bridge: BridgeService) {
    with_ui(|u| {
        u.pane.set_tabs_enabled(true);
        u.bridge = Some(bridge);
    });
}

/// 終わるとき: 通信の窓口を返す(止めるのは呼んだ側。止めるとスレッドの終わりを待つので、借りたまま止めない)。
pub fn take_bridge() -> Option<BridgeService> {
    with_ui(|u| u.bridge.take()).flatten()
}

/// 通信の合図と 50ms のタイマーから。届いたものをペインへ渡し、ログに書く。
pub fn on_bridge() {
    let now = Instant::now();
    let effects = with_ui(|u| {
        let Some(bridge) = u.bridge.as_mut() else {
            return Vec::new();
        };
        let events = bridge.pump();
        let mut effects = Vec::new();
        for e in events {
            match e {
                BridgeEvent::Log { warn: true, text } => log::warn(&text),
                BridgeEvent::Log { warn: false, text } => log::info(&text),
                BridgeEvent::Connection(c) => effects.extend(u.pane.set_connected(c)),
                BridgeEvent::Protocol(p) => effects.extend(u.pane.set_protocol_ok(p)),
                BridgeEvent::Tabs(tabs) => effects.extend(u.pane.set_tabs(tabs, now)),
                BridgeEvent::Result { id, ok, error } => {
                    // タブの例外の返事(段階2e)は、例外の段階で扱う。
                    if let Some(e) = u.pane.tab_solo_result(id, ok, &error, &mut u.audio, now) {
                        effects.extend(e);
                        continue;
                    }
                    if !ok {
                        log::info(&format!("bridge: command {id} failed: {error}"));
                        // 失敗したら状態を取り直して、表示を本当の値に戻す(Python 版と同じ)。
                        if let Some(b) = u.bridge.as_mut() {
                            b.resync();
                        }
                    }
                    effects.extend(u.pane.tab_result(id, ok, &error, now));
                }
                BridgeEvent::SoloTabInvalidated(r) => {
                    log::info(&format!("bridge: solo invalidated {r}"));
                    effects.extend(u.pane.on_tab_solo_invalidated(&r));
                }
            }
        }
        effects
    })
    .unwrap_or_default();
    run_effects(effects);
}

/// ペインが積んだタブへの命令を、拡張へ送る。番号をペインへ返して、結果で表示を直せるようにする。
fn send_tab_commands(u: &mut Ui) {
    // SMTC の命令(段階1e-3)。番号と結果は、タブの命令と同じ道で扱う。
    for c in u.pane.take_media_commands() {
        let id = match u.smtc.as_mut() {
            Some(smtc) => smtc.command(&c.aumid, c.op.clone(), &c.track),
            None => continue,
        };
        u.pane.track_tab_command(id, &c.key, c.name());
    }
    let commands = u.pane.take_tab_commands();
    send_bridge_commands(u, commands);
    // タブの例外のワーカーへの頼み(段階2e)は、拡張への命令のあとに送る。ログもここで書く。
    u.pane.flush_tab_solo_audio(&mut u.audio);
    for line in u.pane.take_tab_solo_log() {
        log::info(&line);
    }
}

fn send_bridge_commands(u: &mut Ui, commands: Vec<otosata::pane::tabs::TabCommand>) {
    if commands.is_empty() {
        return;
    }
    let Some(bridge) = u.bridge.as_mut() else {
        u.pane.cancel_activation();
        return;
    };
    for c in commands {
        let id = match &c.op {
            TabOp::Volume(v) => bridge.set_tab_volume(&c.tab, *v),
            TabOp::Mute(m) => Some(bridge.set_tab_mute(&c.tab, *m)),
            TabOp::Activate => {
                grant_foreground(u.pane.browser_exe(), u.pane.mode);
                Some(bridge.activate_tab(&c.tab))
            }
            TabOp::Play(play) => bridge.play_tab(&c.tab, *play),
            TabOp::Seek { value, relative } => bridge.seek_tab(&c.tab, *value, *relative),
            TabOp::SoloStart => Some(bridge.start_tab_solo(&c.tab)),
            TabOp::SoloRestore(tab_id) => Some(bridge.restore_tab_solo(*tab_id)),
        };
        match id {
            Some(id) => u.pane.track_tab_command(id, &c.key, c.op.name()),
            None if c.op == TabOp::Activate => u.pane.cancel_activation(),
            None => {}
        }
    }
}

/// タブへ移動する直前に、ブラウザへ前面に出る許可を渡す(窓が1つのプロセスに定まるときだけ)。
/// EnumWindows は自分の callback を呼ぶだけで、こちらの窓へ知らせを送らないので、借りたまま呼んでよい。
fn grant_foreground(exe: Option<&str>, mode: Mode) {
    let Some(exe) = exe else {
        log::info(&format!(
            "tab foreground grant mode={mode:?} ok=false reason=no unambiguous browser exe"
        ));
        return;
    };
    match super::foreground::unique_window_pid(exe) {
        Ok(pid) => {
            let ok = super::foreground::allow(pid);
            let reason = if ok {
                "unique pid"
            } else {
                "AllowSetForegroundWindow refused"
            };
            log::info(&format!(
                "tab foreground grant mode={mode:?} ok={ok} reason={reason}"
            ));
        }
        Err(reason) => log::info(&format!(
            "tab foreground grant mode={mode:?} ok=false reason={reason}"
        )),
    }
}

/// `Effect` を Win32 で行う。借用を外してから呼ぶこと。
fn run_effects(effects: Vec<Effect>) {
    // ペインが積んだタブへの命令を先に送る(ペインへの入力のあとは、必ずここを通る)。
    with_ui(send_tab_commands);
    let Some(hwnd) = with_ui(|u| u.hwnd) else {
        return;
    };
    for effect in effects {
        match effect {
            Effect::Show(mode) => {
                // 開いている間だけ SMTC を読む(開いた瞬間にすぐ読む)。
                with_ui(|u| u.smtc.as_mut().map(|s| s.set_active(true)));
                place_and_show(hwnd, mode)
            }
            Effect::Activate => unsafe {
                set_noactivate(hwnd, false);
                // ホットキー・トレイを受けた直後なので、前面に出る権利がある(SPEC §2)。
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(Some(hwnd));
            },
            Effect::Hide => {
                with_ui(|u| {
                    u.shown = None;
                    u.region = None;
                    u.smtc.as_mut().map(|s| s.set_active(false))
                });
                let tip = with_ui(|u| {
                    u.tip_at = None;
                    u.tip
                })
                .flatten();
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    if let Some(tip) = tip {
                        SendMessageW(tip, TTM_POP, None, None);
                    }
                }
            }
            Effect::Redraw => {}
            Effect::Front(index) => bring_to_front(index),
            Effect::OpenSoundSettings => open_sound_settings(),
        }
    }
    // 組を開いた/畳んだら、設定に覚える(次に開くときもその状態で始める)。
    if let Some(open) = with_ui(|u| u.pane.take_group_toggled()).flatten() {
        super::resident::remember_group_open(open);
    }
    redraw(hwnd);
}

/// 滑りの位置に合わせて窓の形を切り、描き直す。滑りの途中ならタイマーを回す。
///
/// 描き直すのは、前に頼んだ「描くものの一覧」と比べて変わった所だけ(段階3 F5)。ペインを開いている
/// 間は 50ms ごとにここへ来るので、毎回全部を描くと、メーターの棒のために名前やアイコンの文字まで
/// 描き直すことになる(Python 版は Qt がメーターの部品だけを描き直していた)。
fn redraw(hwnd: HWND) {
    let now = Instant::now();
    let Some((visible_w, h, animating, region_changed, dirty)) = with_ui(|u| {
        if !u.pane.is_visible() {
            return None;
        }
        let visible_w = (u.w as f32 * u.pane.slide_visible(now)).round() as i32;
        u.offset_x = visible_w - u.w;
        let animating = u.pane.is_animating();
        let list = pane_view::draw_list(&u.pane, &current_layout(u), &u.colors);
        let frame = (u.w, u.h, u.dpi, u.offset_x);
        // None なら全部。滑りの途中は板ごと動くので、いつも全部。
        let dirty = match &u.shown {
            Some((old, f)) if *f == frame && !animating => dirty_rects(old, &list),
            _ => None,
        };
        u.shown = Some((list, frame));
        // 高さも見る: 幅が頭打ちのまま高さだけ変わる(拡大率の変更など)と、下が切れたままになる。
        let region_changed = u.region != Some((visible_w, u.h));
        Some((visible_w, u.h, animating, region_changed, dirty))
    })
    .flatten() else {
        return;
    };
    unsafe {
        if region_changed {
            // 見えている幅だけを窓の形にする(左隣のモニタへはみ出さない)。リージョンは渡したあと Windows のもの。
            // 渡せたら Windows のもの、渡せなかったらこちらで返す。
            let region = CreateRectRgn(0, 0, visible_w.max(0), h);
            if !region.is_invalid() {
                if SetWindowRgn(hwnd, Some(region), false) != 0 {
                    with_ui(|u| u.region = Some((visible_w, h)));
                } else {
                    let _ = DeleteObject(region.into());
                }
            }
        }
        let asked = match dirty {
            None => InvalidateRect(Some(hwnd), None, false).as_bool(),
            Some(rects) => {
                let offset_x = with_ui(|u| u.offset_x).unwrap_or(0);
                rects.iter().all(|r| {
                    let rc = RECT {
                        left: r.left + offset_x,
                        top: r.top,
                        right: r.right + offset_x,
                        bottom: r.bottom,
                    };
                    InvalidateRect(Some(hwnd), Some(&rc), false).as_bool()
                })
            }
        };
        if !asked {
            forget_shown(); // 頼めなかった所が古いまま残らないよう、次は全部を描く
        }
        if animating {
            SetTimer(Some(hwnd), TIMER_ANIM, ANIM_MS, None);
        } else {
            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
        }
    }
}

/// 次の描き直しで、前と比べずに全部を描く。
fn forget_shown() {
    with_ui(|u| u.shown = None);
}

/// 出す場所を決めて出す。DPI は、目的のモニタに置いた窓から取る(Codex の指摘)。
fn place_and_show(hwnd: HWND, mode: Mode) {
    let monitor = match with_ui(|u| u.open_at.take()).flatten() {
        Some(pt) => unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) },
        None => target_monitor(hwnd, mode),
    };
    let Some(work) = work_area(monitor) else {
        log::warn("pane: monitor info unavailable");
        return;
    };
    unsafe {
        // 隠したまま目的のモニタへ動かしてから、その窓の DPI を読む。
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            work.left,
            work.top,
            1,
            1,
            SWP_NOACTIVATE,
        );
    }
    let dpi = match unsafe { GetDpiForWindow(hwnd) } {
        0 => 96,
        d => d,
    };
    let rect = pane_rect(work, dpi);
    let dark = is_dark();
    with_ui(|u| {
        u.w = rect.width();
        u.h = rect.height();
        if u.fonts.dpi != dpi {
            u.fonts = Fonts::new(dpi);
        }
        u.dpi = dpi;
        u.colors = pane_view::palette(dark, u.bar_color.as_deref());
        u.pane.set_viewport(viewport_logical(u.h, dpi));
        u.offset_x = -u.w;
        u.tracking = false;
        u.shown = None;
        u.region = None;
    });
    log::info(&format!(
        "pane open mode={mode:?} dpi={dpi} rect=({},{} {}x{})",
        rect.left,
        rect.top,
        rect.width(),
        rect.height()
    ));
    unsafe {
        set_noactivate(hwnd, mode == Mode::Mouse);
        SetWindowRgn(hwnd, Some(CreateRectRgn(0, 0, 0, rect.height())), false);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
    }
}

unsafe fn set_noactivate(hwnd: HWND, on: bool) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let flag = WS_EX_NOACTIVATE.0 as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, if on { ex | flag } else { ex & !flag });
    }
}

/// マウスのときはカーソルのモニタ。キーのときは前面の窓のモニタ、取れなければカーソルのモニタ(SPEC §2)。
fn target_monitor(own: HWND, mode: Mode) -> HMONITOR {
    unsafe {
        let foreground = GetForegroundWindow();
        if mode == Mode::Key && !foreground.is_invalid() && foreground != own {
            return MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST);
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
    }
}

fn work_area(monitor: HMONITOR) -> Option<Rect> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.ok().ok()?;
    let w = info.rcWork;
    Some(Rect {
        left: w.left,
        top: w.top,
        right: w.right,
        bottom: w.bottom,
    })
}

/// アプリをダークで表示する設定か(設定 → 個人用設定 → 色 → 「アプリ モード」)。
fn is_dark() -> bool {
    let mut value = 1u32;
    let mut size = size_of::<u32>() as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    err.is_ok() && value == 0
}

fn cursor_inside() -> bool {
    let Some(hwnd) = with_ui(|u| u.hwnd) else {
        return false;
    };
    unsafe {
        let mut pt = POINT::default();
        let mut rc = RECT::default();
        GetCursorPos(&mut pt).is_ok()
            && GetWindowRect(hwnd, &mut rc).is_ok()
            && pt.x >= rc.left
            && pt.x < rc.right
            && pt.y >= rc.top
            && pt.y < rc.bottom
    }
}

fn lparam_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

fn current_layout(u: &Ui) -> Layout {
    layout(&u.pane, u.w, u.h, u.dpi)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let now = Instant::now();
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return LRESULT(1), // 全部を自分で描くので、消さない(ちらつき防止)
        WM_TIMER if wparam.0 == TIMER_ANIM => {
            let inside = cursor_inside();
            let effects = with_ui(|u| u.pane.tick(now, inside, &mut u.audio)).unwrap_or_default();
            run_effects(effects);
        }
        WM_KEYDOWN => {
            let key = match wparam.0 as u16 {
                v if v == VK_UP.0 => Key::Up,
                v if v == VK_DOWN.0 => Key::Down,
                v if v == VK_LEFT.0 => Key::Left,
                v if v == VK_RIGHT.0 => Key::Right,
                v if v == VK_ESCAPE.0 => Key::Escape,
                0x4D => Key::M,
                v if v == VK_RETURN.0 => Key::Enter,
                v if v == VK_SPACE.0 => Key::Space,
                v if v == VK_TAB.0 => Key::Tab,
                0x50 => Key::P,
                0x53 => Key::S,
                _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            };
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            let effects =
                with_ui(|u| u.pane.key(key, shift, &mut u.audio, now)).unwrap_or_default();
            run_effects(effects);
        }
        WM_MOUSEMOVE => {
            let (x, y) = lparam_xy(lparam);
            let (start_tracking, effects, tip) = with_ui(|u| {
                let start = !u.tracking;
                if start {
                    u.tracking = true;
                    u.pane.mouse_enter();
                }
                let mut effects = Vec::new();
                let l = current_layout(u);
                if let Some(index) = u.pane.dragging_index()
                    && let Some(rl) = l.rows.iter().find(|r| r.index == index)
                {
                    let value = slider_value(&rl.slider, x - u.offset_x);
                    effects = u.pane.drag_move(value, &mut u.audio, now);
                }
                // シークバーを掴んでいる: 行き先を動かす(送るのは離したとき)。
                if let Some(index) = u.pane.seek_dragging_index()
                    && let Some(seek) = l
                        .rows
                        .iter()
                        .find(|r| r.index == index)
                        .and_then(|r| r.play.and_then(|p| p.seek))
                {
                    effects = u
                        .pane
                        .seek_drag_move(pane_view::seek_permille(&seek, x - u.offset_x));
                }
                // 名前の上か(消えた行は「終了」の印の手前まで、ほかは印の場所まで名前を描いている)。
                let hover = l.rows.iter().find_map(|rl| {
                    let row = &u.pane.rows[rl.index];
                    let right = if row.gone {
                        rl.name.right
                    } else {
                        rl.badge.right
                    };
                    let r = Rect {
                        left: rl.name.left + u.offset_x,
                        top: rl.name.top,
                        right: right + u.offset_x,
                        bottom: rl.name.bottom,
                    };
                    let inside = x >= r.left && x < r.right && y >= r.top && y < r.bottom;
                    inside.then(|| (rl.index, r, row.name.clone()))
                });
                let at = hover.as_ref().map(|(i, r, _)| (*i, *r));
                let tip = match u.tip {
                    Some(tip) if at != u.tip_at => {
                        u.tip_at = at;
                        let text = hover.map(|(_, _, name)| name).unwrap_or_default();
                        Some((tip, at.map(|(_, r)| r), text))
                    }
                    _ => None,
                };
                (start, effects, tip)
            })
            .unwrap_or_default();
            if let Some((tip, at, text)) = tip {
                update_tooltip(tip, hwnd, at, &text);
            }
            if start_tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            run_effects(effects);
        }
        WM_MOUSELEAVE => {
            with_ui(|u| {
                u.tracking = false;
                u.pane.mouse_leave(now);
            });
        }
        WM_LBUTTONDOWN => {
            let (x, y) = lparam_xy(lparam);
            let (grab, effects) = with_ui(|u| {
                let l = current_layout(u);
                match hit_test(&l, x - u.offset_x, y) {
                    Some(Hit::Mute(i)) => (false, u.pane.click_mute(i, &mut u.audio, now)),
                    Some(Hit::Slider(i, v)) => {
                        let mut e = u.pane.select(i);
                        e.extend(u.pane.drag_start(i, v, &mut u.audio, now));
                        (u.pane.is_dragging(), e)
                    }
                    Some(Hit::Row(i)) => (false, u.pane.select(i)),
                    Some(Hit::Title(i)) => (false, u.pane.click_title(i, now)),
                    Some(Hit::Group(i)) => {
                        let mut e = u.pane.select(i);
                        e.extend(u.pane.toggle_group());
                        (false, e)
                    }
                    Some(Hit::Play(i)) => {
                        let mut e = u.pane.select(i);
                        e.extend(u.pane.toggle_play(i, now));
                        (false, e)
                    }
                    Some(Hit::Seek(i, pm)) => {
                        let mut e = u.pane.select(i);
                        e.extend(u.pane.seek_drag_start(i, pm, now));
                        (u.pane.is_dragging(), e)
                    }
                    Some(Hit::Devices(i)) => {
                        let mut e = u.pane.select(i);
                        e.extend(u.pane.toggle_devices());
                        (false, e)
                    }
                    Some(Hit::Device(i)) => (false, u.pane.choose_device(i, &mut u.audio, now)),
                    Some(Hit::Solo(i)) => {
                        let mut e = u.pane.select(i);
                        e.extend(u.pane.toggle_solo(i, &mut u.audio, now));
                        (false, e)
                    }
                    Some(Hit::Pin) => (false, u.pane.set_pinned(!u.pane.pinned)),
                    None => (false, Vec::new()),
                }
            })
            .unwrap_or_default();
            if grab {
                unsafe {
                    SetCapture(hwnd);
                }
            }
            run_effects(effects);
        }
        WM_LBUTTONUP => unsafe {
            // 離したら掴みを外す(WM_CAPTURECHANGED で drag_end が呼ばれる)。
            let _ = ReleaseCapture();
        },
        WM_CAPTURECHANGED => {
            let effects = with_ui(|u| {
                let mut e = Vec::new();
                if u.pane.dragging_index().is_some() {
                    e.extend(u.pane.drag_end());
                }
                if u.pane.seek_dragging_index().is_some() {
                    e.extend(u.pane.seek_drag_end(now));
                }
                e
            })
            .unwrap_or_default();
            run_effects(effects);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // WM_MOUSEWHEEL の位置は画面の座標。窓の中の座標に直してから、どの行の上かを見る。
            let (sx, sy) = lparam_xy(lparam);
            let mut pt = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut pt);
            }
            let effects = with_ui(|u| {
                let l = current_layout(u);
                match row_at(&l, pt.x - u.offset_x, pt.y) {
                    // 行の上なら、その行の音量(一覧はスクロールしない。Python 版と同じ)。
                    Some(i) => u.pane.wheel_row(i, delta, &mut u.audio, now),
                    None => u.pane.scroll_by(-delta * WHEEL_SCROLL / 120),
                }
            })
            .unwrap_or_default();
            run_effects(effects);
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
            let effects = with_ui(|u| u.pane.activation(active, now)).unwrap_or_default();
            run_effects(effects);
        }
        // マウスで開いたときは、押されても前面に出ない。
        WM_MOUSEACTIVATE if with_ui(|u| u.pane.mode) == Some(Mode::Mouse) => {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_DPICHANGED => on_dpi_changed(hwnd, (wparam.0 & 0xFFFF) as u32),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

/// 窓が別の拡大率のモニタへ移った・拡大率が変わった。寸法・フォント・判定をまとめて作り直す。
fn on_dpi_changed(hwnd: HWND, dpi: u32) {
    let visible = with_ui(|u| {
        if u.fonts.dpi != dpi {
            u.fonts = Fonts::new(dpi);
        }
        u.dpi = dpi;
        u.pane.is_visible()
    })
    .unwrap_or(false);
    if !visible {
        return; // 出す前の位置合わせの途中。place_and_show が続きをする。
    }
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let Some(work) = work_area(monitor) else {
        return;
    };
    let rect = pane_rect(work, dpi);
    with_ui(|u| {
        u.w = rect.width();
        u.h = rect.height();
        u.pane.set_viewport(viewport_logical(u.h, dpi));
    });
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            SWP_NOACTIVATE,
        );
    }
    redraw(hwnd);
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        // BeginPaint は消す知らせ(WM_ERASEBKGND)をその場で送ってくることがあるので、借りる前に呼ぶ。
        // その知らせは借りずに返している(wndproc)。
        let hdc = BeginPaint(hwnd, &mut ps);
        // ここから先の GDI は、こちらの窓へ知らせを送り返さない。だから借りたまま描いてよい
        // (フォントは Ui の持ち物なので、借りている間しか使えない)。
        with_ui(|u| {
            if u.w <= 0 || u.h <= 0 {
                return;
            }
            let l = current_layout(u);
            let list = pane_view::draw_list(&u.pane, &l, &u.colors);
            // 描き直しを頼まれた範囲(窓の座標)を、板の座標に直す。その範囲に色が乗るものだけを描く。
            let p = ps.rcPaint;
            let dirty = Rect {
                left: p.left - u.offset_x,
                top: p.top,
                right: p.right - u.offset_x,
                bottom: p.bottom,
            };
            let list: Vec<Draw> = list.into_iter().filter(|d| touches(d, &dirty)).collect();
            // 裏の画面(メモリ DC)に描いてから、頼まれた範囲だけを1回で写す(ちらつき防止)。
            let mem = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, u.w, u.h);
            if mem.is_invalid() || bmp.is_invalid() {
                // 裏の画面が作れなかった: 描けなかった所を古いまま残さないよう、次は全部を描く。
                u.shown = None;
                if !bmp.is_invalid() {
                    let _ = DeleteObject(bmp.into());
                }
                if !mem.is_invalid() {
                    let _ = DeleteDC(mem);
                }
                return;
            }
            let old_bmp = SelectObject(mem, bmp.into());
            paint_list(mem, &list, &u.fonts);
            let copied = BitBlt(
                hdc,
                p.left,
                p.top,
                p.right - p.left,
                p.bottom - p.top,
                Some(mem),
                dirty.left,
                dirty.top,
                SRCCOPY,
            );
            if copied.is_err() {
                u.shown = None;
            }
            SelectObject(mem, old_bmp);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
        });
        let _ = EndPaint(hwnd, &ps);
    }
}
