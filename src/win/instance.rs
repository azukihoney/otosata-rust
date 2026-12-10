//! 二重起動の防止と、常駐への命令の送り方(段階1a-1)。
//!
//! - 名前付きミューテックスで「最初の1つ」を決める。2つ同時に起動しても、作れるのは片方だけ。
//! - 常駐は見えない制御用の窓を持つ。2つ目の起動はその窓を窓クラスで探し、命令番号を送る。
//!
//! Python 版の Otosata とは別の名前なので、Python 版との同時起動はここでは防げない。
//! そちらはホットキーが取れないことで気づいて止まる(`resident.rs`)。

use std::thread::sleep;
use std::time::{Duration, Instant};

use otosata::cli::{ACK, Lookup, RemoteCommand};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_TIMEOUT, GetLastError, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SMTO_ABORTIFHUNG, SMTO_NORMAL, SendMessageTimeoutW, WM_APP,
};
use windows::core::{PCWSTR, w};

/// ミューテックスの名前。`Local\` はログオンしているセッションごとの名前の置き場。
const MUTEX_NAME: PCWSTR = w!("Local\\OtosataRust.Instance");

/// 常駐の制御用の窓の窓クラス。2つ目の起動はこの名前で探す。
pub const CONTROL_CLASS: PCWSTR = w!("OtosataRust.Control");

/// 常駐へ命令を送る窓メッセージ。wParam に `RemoteCommand::code()`。
pub const WM_REMOTE: u32 = WM_APP + 1;

/// ミューテックスはあるのに窓がまだ無い(常駐が起動の途中)とき、窓が現れるのを待つ長さ。
const FIND_WAIT: Duration = Duration::from_secs(3);
const FIND_POLL: Duration = Duration::from_millis(50);
/// 常駐の返事を待つ長さ。常駐は受け取ったらすぐ返す(中身は後でやる)ので、短くてよい。
const SEND_TIMEOUT_MS: u32 = 2000;

/// 自分が最初の1つだったときに持つミューテックス。
/// 持っている間は、ほかの起動が「常駐がいる」とわかる。Drop で閉じる(= 常駐の終わり)。
pub struct InstanceGuard(HANDLE);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // このハンドルは acquire() で作ったもので、ほかに持ち主はいない。
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// ミューテックスを作ってみる。自分が最初なら `Some(guard)`、すでにあれば `None`。
pub fn acquire() -> windows::core::Result<Option<InstanceGuard>> {
    unsafe {
        let handle = CreateMutexW(None, false, MUTEX_NAME)?;
        // 作れても、同じ名前がすでにあれば「開いた」だけ。そのときは GetLastError で分かる。
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            Ok(None)
        } else {
            Ok(Some(InstanceGuard(handle)))
        }
    }
}

/// 常駐の制御用の窓を探して、命令を1回だけ送る。届いたか分からなくても送り直さない。
pub fn send(cmd: RemoteCommand) -> Lookup {
    let deadline = Instant::now() + FIND_WAIT;
    let hwnd = loop {
        match unsafe { FindWindowW(CONTROL_CLASS, PCWSTR::null()) } {
            Ok(h) if !h.is_invalid() => break h,
            _ if Instant::now() >= deadline => return Lookup::NoWindow,
            _ => sleep(FIND_POLL),
        }
    };
    let mut result = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_REMOTE,
            WPARAM(cmd.code()),
            LPARAM(0),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            SEND_TIMEOUT_MS,
            Some(&mut result),
        )
    };
    if sent.0 == 0 {
        let err = unsafe { GetLastError() };
        // 返事が来ないまま期限が来たときは、ERROR_TIMEOUT か 0(止まっている窓)になる。
        return if err == ERROR_TIMEOUT || err.0 == 0 {
            Lookup::Timeout
        } else {
            Lookup::Refused(err.0)
        };
    }
    if result == ACK {
        Lookup::Delivered
    } else {
        Lookup::NoAck
    }
}
