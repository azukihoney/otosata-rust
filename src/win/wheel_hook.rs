//! タスクバーの上のホイールを拾う(段階1b。SPEC §2)。試作④(`examples/probe_wheel_hook.rs`)を常駐へ入れたもの。
//!
//! - `WH_MOUSE_LL` を専用のスレッドとメッセージループで受ける。入力は横取りしない(必ず次へ渡す)。
//! - フックの中では判定(`otosata::wheel::WheelGate`)と、制御用の窓への `PostMessageW` だけ。
//!   GUI・音量・ログには触れない(遅いと Windows に黙って外される)。
//! - 開くと決めたら、物理ピクセルの座標を wParam(x)・lParam(y)に載せて送る。

use std::cell::RefCell;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use otosata::wheel::{WheelGate, is_taskbar};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, FindWindowExW, GA_ROOT, GetAncestor, GetClassNameW, GetMessageW, GetWindowRect,
    HC_ACTION, MSG, MSLLHOOKSTRUCT, PostMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_MOUSE_LL, WM_MOUSEWHEEL, WM_QUIT, WindowFromPoint,
};
use windows::core::w;

/// フックのスレッドの持ち物。フックの関数は引数で自分のデータを受け取れないので、
/// そのスレッド専用の置き場(thread_local)に置く(試作④と同じ)。
struct HookState {
    gate: WheelGate,
    /// 知らせる先(制御用の窓)。HWND はスレッドをまたげない型なので、数で持ってきて戻す。
    control: usize,
    message: u32,
}

thread_local! {
    static STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

/// 動いているフック。`stop` で外してスレッドを終える。
pub struct WheelHook {
    thread: Option<JoinHandle<()>>,
    tid: u32,
}

impl WheelHook {
    /// フックのスレッドを始める。入れられなければ Err(Windows のエラー)。
    /// 開くと決めたら、`control` へ `message` を積む(wParam = x、lParam = y)。
    pub fn start(control: HWND, message: u32) -> Result<WheelHook, String> {
        let raw = control.0 as usize;
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("otosata-wheel-hook".to_owned())
            .spawn(move || run(raw, message, tx))
            .map_err(|e| e.to_string())?;
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(tid)) => Ok(WheelHook {
                thread: Some(thread),
                tid,
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err("フックのスレッドから返事がない".to_owned()),
        }
    }

    /// フックのスレッドのメッセージループへ WM_QUIT を送り、フックを外して終わるのを待つ。
    pub fn stop(mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// フックのスレッド: フックを入れ、メッセージループを回し、WM_QUIT で外す。
fn run(control: usize, message: u32, ready: mpsc::Sender<Result<u32, String>>) {
    STATE.with(|s| {
        *s.borrow_mut() = Some(HookState {
            gate: WheelGate::default(),
            control,
            message,
        })
    });
    let hook = unsafe {
        let module = GetModuleHandleW(None).ok();
        SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), module.map(Into::into), 0)
    };
    let hook = match hook {
        Ok(h) => h,
        Err(e) => {
            let _ = ready.send(Err(e.to_string()));
            return;
        }
    };
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
    // 低レベルのフックは、このスレッドがメッセージを待っている間に呼ばれる。
    // GetMessageW の -1(エラー)でも抜ける(`.0 > 0` の間だけ回す)。
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {}
    unsafe {
        let _ = UnhookWindowsHookEx(hook);
    }
}

/// Windows がマウスの入力ごとに呼ぶ。判定と通知だけをして、必ず次へ渡す。
unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam.0 as u32 == WM_MOUSEWHEEL {
        // lparam は MSLLHOOKSTRUCT へのポインタ(Windows の約束)。
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let delta = (info.mouseData >> 16) as u16 as i16;
        // 下向きは、窓を調べる前に捨てる(フックの中は短く)。
        if delta > 0 {
            observe(info.pt, delta);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn observe(pt: POINT, delta: i16) {
    let (class, in_tray) = unsafe {
        let hit = WindowFromPoint(pt);
        let root = GetAncestor(hit, GA_ROOT);
        let class = class_name(root);
        let in_tray = is_taskbar(&class) && in_tray(root, pt);
        (class, in_tray)
    };
    let target = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let state = s.as_mut()?;
        let open = state.gate.on_wheel(&class, in_tray, delta, Instant::now());
        open.then_some((state.control, state.message))
    });
    if let Some((control, message)) = target {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(control as *mut _)),
                message,
                WPARAM(pt.x as isize as usize),
                LPARAM(pt.y as isize),
            );
        }
    }
}

unsafe fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

/// 1枚目のタスクバーのトレイ(音量・時計)の中か。2枚目のタスクバーにはトレイの窓が無い。
unsafe fn in_tray(taskbar: HWND, pt: POINT) -> bool {
    let Ok(tray) = (unsafe { FindWindowExW(Some(taskbar), None, w!("TrayNotifyWnd"), None) })
    else {
        return false;
    };
    let mut r = RECT::default();
    if unsafe { GetWindowRect(tray, &mut r) }.is_err() {
        return false;
    }
    r.left <= pt.x && pt.x < r.right && r.top <= pt.y && pt.y < r.bottom
}
