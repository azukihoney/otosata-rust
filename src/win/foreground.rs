//! タブへ移動するときに、ブラウザへ前面に出る許可を渡す(段階1c-2。SPEC §4)。Python 版の
//! `winapi.unique_window_pid`・`allow_foreground_pid`・`app_windows` にあたる。
//!
//! ペインはホットキーで前面に出ているので、前面を譲る権利を持っている。その exe のタスクバーに出る窓が
//! 1つのプロセスに定まるときだけ `AllowSetForegroundWindow` で許可を渡す(どのプロセスか曖昧なら渡さない)。

use std::collections::HashSet;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE,
    SetForegroundWindow, ShowWindow, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

/// その exe の、タスクバーに出る種類の窓(見えている・持ち主なし・ツール窓でない・題名あり)が
/// 1つのプロセスに属するなら、その番号。違えば理由。
pub fn unique_window_pid(exe: &str) -> Result<u32, &'static str> {
    if exe.is_empty() {
        return Err("no exe");
    }
    let want = exe.to_lowercase();
    let mut pids: Vec<u32> = Vec::new();
    unsafe {
        // EnumWindows は窓ごとに callback を呼ぶ。集める先(pids)の場所を LPARAM に載せて渡す。
        let _ = EnumWindows(Some(collect), LPARAM(&mut pids as *mut Vec<u32> as isize));
    }
    unique_pid(pids, |pid| {
        process_exe(pid).is_some_and(|p| p.to_lowercase() == want)
    })
}

/// 窓の持ち主の番号の並び(同じ番号が何度出てもよい)から、その exe のものが1つのプロセスに定まるか
/// (段階2f で判断を出した。Python 版 `test_fixes.ForegroundTest.test_unique_pid_only`)。
fn unique_pid(pids: Vec<u32>, is_target: impl Fn(u32) -> bool) -> Result<u32, &'static str> {
    let mut same: HashSet<u32> = HashSet::new();
    let mut checked: HashSet<u32> = HashSet::new();
    for pid in pids {
        if checked.insert(pid) && is_target(pid) {
            same.insert(pid);
        }
    }
    match same.len() {
        0 => Err("no window"),
        1 => Ok(same.into_iter().next().unwrap_or(0)),
        _ => Err("ambiguous pid"),
    }
}

/// その exe の一番前の窓を、最小化していれば元に戻して前に出す(Python 版の `bring_exe_to_front`)。
/// ペインが前面にいる間(ホットキーで開いた)に呼ぶ。
pub fn bring_exe_to_front(exe: &str) -> bool {
    if exe.is_empty() {
        return false;
    }
    let want = exe.to_lowercase();
    let mut found: Vec<(isize, u32)> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(collect_windows),
            LPARAM(&mut found as *mut Vec<(isize, u32)> as isize),
        );
    }
    // EnumWindows は前にある窓から順に呼ぶ(Z 順)。その exe の最初の窓が一番前。
    let Some(hwnd) = found
        .into_iter()
        .find(|(_, pid)| process_exe(*pid).is_some_and(|p| p.to_lowercase() == want))
        .map(|(h, _)| HWND(h as *mut _))
    else {
        return false;
    };
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd).as_bool()
    }
}

/// タスクバーに出る種類の窓を、(窓, プロセス番号)で集める。
unsafe extern "system" fn collect_windows(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        let found = &mut *(lparam.0 as *mut Vec<(isize, u32)>);
        if let Some(pid) = taskbar_window_pid(hwnd) {
            found.push((hwnd.0 as isize, pid));
        }
    }
    BOOL(1)
}

/// タスクバーに出る種類の窓(見えている・持ち主なし・ツール窓でない・題名あり)なら、そのプロセスの番号。
unsafe fn taskbar_window_pid(hwnd: HWND) -> Option<u32> {
    unsafe {
        let tool = (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW.0 != 0;
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|h| !h.is_invalid());
        if !IsWindowVisible(hwnd).as_bool() || owned || tool || GetWindowTextLengthW(hwnd) == 0 {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (pid != 0).then_some(pid)
    }
}

/// 前面に出る許可を渡す。
pub fn allow(pid: u32) -> bool {
    pid > 0 && unsafe { AllowSetForegroundWindow(pid) }.is_ok()
}

/// EnumWindows から窓ごとに呼ばれる。タスクバーに出る種類の窓なら、そのプロセスの番号を集める。
unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        let pids = &mut *(lparam.0 as *mut Vec<u32>);
        if let Some(pid) = taskbar_window_pid(hwnd) {
            pids.push(pid);
        }
    }
    BOOL(1) // 続ける
}

/// プロセスの exe のフルパス。
fn process_exe(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        ok.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

#[cfg(test)]
mod tests {
    use super::unique_pid;

    // test_fixes.ForegroundTest.test_unique_pid_only
    #[test]
    fn foreground_unique_pid_only() {
        let all = |_| true;
        assert_eq!(unique_pid(vec![42, 42], all), Ok(42)); // 窓が2つでも、同じプロセス
        assert_eq!(unique_pid(vec![42, 43], all), Err("ambiguous pid"));
        assert_eq!(unique_pid(vec![], all), Err("no window"));
        // ほかの exe の窓は数えない
        assert_eq!(unique_pid(vec![42, 43], |p| p == 43), Ok(43));
    }
}
