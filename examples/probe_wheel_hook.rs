//! 段階0.5 の試作④: タスクバーの上のホイールを、低レベルのマウスフックで拾う。
//!
//! 入力は横取りしない(必ず次へ渡す)。60 秒間、ホイールを回した場所の判定をコンソールへ出して終わる。
//! 実行: `cargo run --example probe_wheel_hook`

use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use otosata::wheel::{WheelGate, is_taskbar};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, FindWindowExW, GA_ROOT, GetAncestor, GetClassNameW, GetMessageW, GetWindowRect,
    HC_ACTION, MSG, MSLLHOOKSTRUCT, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_MOUSE_LL, WM_MOUSEWHEEL, WM_QUIT, WindowFromPoint,
};
use windows::core::w;

const RUN_FOR: Duration = Duration::from_secs(60);

/// フックからメインのスレッドへ渡す、1回分のホイールの観測。
#[derive(Debug)]
struct Wheel {
    x: i32,
    y: i32,
    delta: i16,
    class: String,
    in_tray: bool,
    open: bool,
    at: Instant,
}

/// フックの関数は Windows から呼ばれ、引数で自分のデータを受け取れない。
/// フックはそれを入れたスレッドで呼ばれるので、そのスレッド専用の置き場(thread_local)に持たせる。
struct HookState {
    gate: WheelGate,
    tx: Sender<Wheel>,
}

thread_local! {
    static STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

fn main() {
    let (tx, rx) = mpsc::channel();
    let (tid_tx, tid_rx) = mpsc::channel();
    let hook_thread = thread::spawn(move || run_hook_thread(tx, tid_tx));

    let Ok(Some(tid)) = tid_rx.recv() else {
        eprintln!("フックを入れられなかった");
        return;
    };
    println!(
        "フックを入れた。{} 秒間、ホイールの判定を出す(タスクバー・トレイ・ほかの窓の上で回してみて)",
        RUN_FOR.as_secs()
    );
    print_events(&rx);

    // フックのスレッドのメッセージループへ「終わって」を送る。
    unsafe {
        let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
    }
    let _ = hook_thread.join();
    println!("フックを外して終了");
}

fn print_events(rx: &Receiver<Wheel>) {
    let start = Instant::now();
    let mut prev: Option<Instant> = None;
    while let Some(left) = RUN_FOR.checked_sub(start.elapsed()) {
        let Ok(w) = rx.recv_timeout(left) else {
            continue;
        };
        let place = if !is_taskbar(&w.class) {
            "ほかの窓"
        } else if w.in_tray {
            "トレイ"
        } else {
            "タスクバー"
        };
        let mark = if w.open { "→ 開く" } else { "" };
        // 前のイベントからの間。1行目と、2秒以上空いたときは区切りの空行を入れる。
        let gap = prev.map(|p| w.at.duration_since(p));
        if gap.is_none_or(|g| g >= Duration::from_secs(2)) {
            println!();
        }
        let gap_text = gap.map_or("     -".to_owned(), |g| format!("{:>6}", g.as_millis()));
        println!(
            "{:>6.1}s 間{gap_text}ms ({:>5},{:>5}) delta={:>5} {place:<6} [{}] {mark}",
            w.at.duration_since(start).as_secs_f64(),
            w.x,
            w.y,
            w.delta,
            w.class
        );
        prev = Some(w.at);
    }
}

/// フック専用のスレッド: フックを入れ、メッセージループを回し、WM_QUIT で外す。
fn run_hook_thread(tx: Sender<Wheel>, tid_tx: Sender<Option<u32>>) {
    STATE.with(|s| {
        *s.borrow_mut() = Some(HookState {
            gate: WheelGate::default(),
            tx,
        })
    });
    let hook = unsafe {
        let module = GetModuleHandleW(None).ok();
        SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), module.map(Into::into), 0)
    };
    let Ok(hook) = hook else {
        let _ = tid_tx.send(None);
        return;
    };
    let _ = tid_tx.send(Some(unsafe { GetCurrentThreadId() }));

    // 低レベルのフックは、このスレッドがメッセージを待っている間に呼ばれる。
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {}
    unsafe {
        let _ = UnhookWindowsHookEx(hook);
    }
}

/// Windows がマウスの入力ごとに呼ぶ。遅いと黙って外されるので、判定と通知だけをして、必ず次へ渡す。
unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam.0 as u32 == WM_MOUSEWHEEL {
        // lparam は MSLLHOOKSTRUCT へのポインタ(Windows の約束)。
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        observe(info.pt, (info.mouseData >> 16) as u16 as i16);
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
    STATE.with(|s| {
        if let Some(state) = s.borrow_mut().as_mut() {
            let now = Instant::now();
            let open = state.gate.on_wheel(&class, in_tray, delta, now);
            let _ = state.tx.send(Wheel {
                x: pt.x,
                y: pt.y,
                delta,
                class,
                in_tray,
                open,
                at: now,
            });
        }
    });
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
