//! 段階0.5 の試作⑤: ペインの代わりの窓を、作業領域の左端に出す。
//!
//! - マウスで呼んだつもり(`Ctrl+Shift+8` の 3 秒後に出す): フォーカスを奪わない。20 秒で消える。
//! - キーで呼んだつもり(`Ctrl+Shift+9`): 前面に出てキーを受け取る。Esc・フォーカスが外れたら消える。
//! - `Ctrl+Shift+0` で終わる。押さなくても 5 分で終わる。
//!
//! 窓はカーソルがあるモニタ(キーのときは前面の窓のモニタ)の DPI で大きさを決める。
//! 本物の Otosata(Python 版)の `Ctrl+Shift+1` とぶつからないよう、キーは `Ctrl+Shift+9` にしてある。
//! 実行: `cargo run --example probe_pane_window`

use std::cell::RefCell;
use std::time::Instant;

use otosata::geometry::{Rect, pane_rect, scale};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DT_LEFT, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FF_DONTCARE,
    FW_NORMAL, FillRect, GetMonitorInfoW, HMONITOR, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, MonitorFromWindow, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE, GetClassNameW,
    GetClientRect, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongPtrW, HWND_TOPMOST,
    IDC_ARROW, KillTimer, LoadCursorW, MA_NOACTIVATE, MSG, PostQuitMessage, RegisterClassW,
    SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TranslateMessage, WA_INACTIVE, WM_ACTIVATE, WM_DESTROY,
    WM_DPICHANGED, WM_HOTKEY, WM_KEYDOWN, WM_MOUSEACTIVATE, WM_PAINT, WM_TIMER, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

const RUN_SECONDS: u64 = 300;
const MOUSE_DELAY_MS: u32 = 3000;
const MOUSE_VISIBLE_SECONDS: u64 = 20;
const HOTKEY_MOUSE: i32 = 1; // Ctrl+Shift+8
const HOTKEY_KEY: i32 = 2; // Ctrl+Shift+9
const HOTKEY_QUIT: i32 = 3; // Ctrl+Shift+0
const TIMER_TICK: usize = 1; // 1 秒ごと: 自動で消す・終了
const TIMER_CHECK: usize = 2; // 出した 0.3 秒後: 前面の窓を確かめる
const TIMER_MOUSE: usize = 3; // Ctrl+Shift+8 の 3 秒後: マウスのつもりで出す
const VK_8: u32 = 0x38;
const VK_9: u32 = 0x39;
const VK_0: u32 = 0x30;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Hidden,
    Mouse,
    Key,
}

struct State {
    start: Instant,
    mode: Mode,
    dpi: u32,
    rect: Rect,
    hide_at: Option<u64>,
    foreground_before: HWND,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// STATE を借りて f を呼ぶ。借りている間に Windows の API を呼ばないこと(後述: 学習ノート)。
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn main() -> windows::core::Result<()> {
    unsafe {
        // 拡大率の違うモニタごとに、本当の DPI で描く(Windows に引き伸ばさせない)。
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        let instance = GetModuleHandleW(None)?;
        let class = w!("OtosataProbePane");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                start: Instant::now(),
                mode: Mode::Hidden,
                dpi: 96,
                rect: Rect {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                hide_at: None,
                foreground_before: HWND::default(),
            })
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Otosata 試作"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let mods = MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT;
        RegisterHotKey(Some(hwnd), HOTKEY_MOUSE, mods, VK_8)?;
        RegisterHotKey(Some(hwnd), HOTKEY_KEY, mods, VK_9)?;
        RegisterHotKey(Some(hwnd), HOTKEY_QUIT, mods, VK_0)?;
        SetTimer(Some(hwnd), TIMER_TICK, 1000, None);
        println!("Ctrl+Shift+8: 3 秒後にマウスのつもりで出す(20 秒で消える)");
        println!("Ctrl+Shift+9: キーのつもりで出す(Esc・ほかをクリックで消える)");
        println!("Ctrl+Shift+0: 終わる(押さなくても 5 分で終わる)");

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for id in [HOTKEY_MOUSE, HOTKEY_KEY, HOTKEY_QUIT] {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
    }
    println!("終了");
    Ok(())
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wparam.0 == TIMER_TICK => on_tick(hwnd),
        WM_TIMER if wparam.0 == TIMER_CHECK => on_check(hwnd),
        WM_TIMER if wparam.0 == TIMER_MOUSE => {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_MOUSE);
            }
            show(hwnd, Mode::Mouse);
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_MOUSE => {
            println!("Ctrl+Shift+8 → 3 秒後に、カーソルのあるモニタへ出す");
            unsafe {
                SetTimer(Some(hwnd), TIMER_MOUSE, MOUSE_DELAY_MS, None);
            }
        }
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_KEY => show(hwnd, Mode::Key),
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_QUIT => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE.0 => {
            println!("Esc → 消す");
            hide(hwnd);
        }
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            if with_state(|s| s.mode) == Some(Mode::Key) {
                println!("フォーカスが外れた → 消す");
                hide(hwnd);
            }
        }
        // マウスのつもりのときは、押されても前面に出ない。
        WM_MOUSEACTIVATE if with_state(|s| s.mode) == Some(Mode::Mouse) => {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_DPICHANGED => {
            // 窓が別の DPI のモニタへ移った。Windows が勧める大きさに合わせる。
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            let dpi = (wparam.0 & 0xFFFF) as u32;
            with_state(|s| s.dpi = dpi);
            println!("DPI が変わった → {dpi}");
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOACTIVATE,
                );
            }
        }
        WM_PAINT => paint(hwnd),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

fn on_tick(hwnd: HWND) {
    let (elapsed, hide_at) = with_state(|s| (s.start.elapsed().as_secs(), s.hide_at)).unwrap();
    if elapsed >= RUN_SECONDS {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    }
    if hide_at.is_some_and(|t| elapsed >= t) {
        println!("{elapsed} 秒: {MOUSE_VISIBLE_SECONDS} 秒たった → 消す");
        hide(hwnd);
    }
}

fn show(hwnd: HWND, mode: Mode) {
    let foreground = unsafe { GetForegroundWindow() };
    // マウスのときはカーソルのモニタ、キーのときは前面の窓のモニタ(SPEC §2)。
    let monitor = unsafe {
        if mode == Mode::Mouse {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST)
        }
    };
    let Some((work, dpi)) = monitor_work_and_dpi(monitor) else {
        println!("モニタの情報が取れなかった");
        return;
    };
    let rect = pane_rect(work, dpi);
    let elapsed = with_state(|s| {
        s.mode = mode;
        s.dpi = dpi;
        s.rect = rect;
        s.foreground_before = foreground;
        s.hide_at =
            (mode == Mode::Mouse).then(|| s.start.elapsed().as_secs() + MOUSE_VISIBLE_SECONDS);
        s.start.elapsed().as_secs()
    })
    .unwrap();
    println!(
        "{elapsed} 秒: {} で出す。DPI {dpi}、位置 ({}, {}) 大きさ {}x{}。前面の窓は [{}]",
        if mode == Mode::Mouse {
            "マウスのつもり"
        } else {
            "キーのつもり"
        },
        rect.left,
        rect.top,
        rect.width(),
        rect.height(),
        class_name(foreground)
    );

    // ここからは STATE を借りていない。SetWindowPos などは、その場で wndproc を呼び返すことがある。
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let no_activate = WS_EX_NOACTIVATE.0 as isize;
        let ex = if mode == Mode::Mouse {
            ex | no_activate
        } else {
            ex & !no_activate
        };
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
        if mode == Mode::Key {
            // ホットキーを受けた直後なので、前面に出る権利がある。
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = InvalidateRect(Some(hwnd), None, true);
        SetTimer(Some(hwnd), TIMER_CHECK, 300, None);
    }
}

fn on_check(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_CHECK);
    }
    let Some((mode, before)) = with_state(|s| (s.mode, s.foreground_before)) else {
        return;
    };
    let now = unsafe { GetForegroundWindow() };
    let verdict = match mode {
        Mode::Mouse if now == before => "前面は変わらず(フォーカスを奪っていない)",
        Mode::Mouse => "前面が変わった(フォーカスを奪った?)",
        Mode::Key if now == hwnd => "この窓が前面(キーを受け取れる)",
        Mode::Key => "この窓が前面になっていない",
        Mode::Hidden => return,
    };
    println!("  0.3 秒後の前面の窓: [{}] → {verdict}", class_name(now));
}

fn hide(hwnd: HWND) {
    with_state(|s| {
        s.mode = Mode::Hidden;
        s.hide_at = None;
    });
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

fn monitor_work_and_dpi(monitor: HMONITOR) -> Option<(Rect, u32)> {
    unsafe {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).ok()?;
        let w = info.rcWork;
        Some((
            Rect {
                left: w.left,
                top: w.top,
                right: w.right,
                bottom: w.bottom,
            },
            dpi_x,
        ))
    }
}

fn paint(hwnd: HWND) {
    let (mode, dpi, rect) = with_state(|s| (s.mode, s.dpi, s.rect)).unwrap();
    let text = format!(
        "Otosata 試作の窓\n\n{}\n\nDPI {dpi}(拡大率 {}%)\n大きさ {}x{}\n\n{}",
        match mode {
            Mode::Mouse => "マウスのつもり: フォーカスを奪わない",
            Mode::Key => "キーのつもり: キーを受け取る",
            Mode::Hidden => "",
        },
        dpi * 100 / 96,
        rect.width(),
        rect.height(),
        match mode {
            Mode::Mouse => "20 秒で消えます",
            _ => "Esc で消えます",
        },
    );
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let brush = CreateSolidBrush(COLORREF(0x0030_2820)); // 0x00BBGGRR: 暗い紺
        FillRect(hdc, &rc, brush);
        let _ = DeleteObject(brush.into());

        let font = CreateFontW(
            -scale(15, dpi),
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            FF_DONTCARE.0 as u32,
            w!("Yu Gothic UI"),
        );
        let old = SelectObject(hdc, font.into());
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(0x00F0_F0F0));
        let pad = scale(16, dpi);
        rc.left += pad;
        rc.top += pad;
        rc.right -= pad;
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(hdc, &mut wide, &mut rc, DT_LEFT | DT_WORDBREAK);
        SelectObject(hdc, old);
        let _ = DeleteObject(font.into());
        let _ = EndPaint(hwnd, &ps);
    }
}

fn class_name(hwnd: HWND) -> String {
    if hwnd.is_invalid() {
        return "(なし)".to_owned();
    }
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}
