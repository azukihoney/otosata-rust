//! Win32 に触る部分(exe の側だけ)。判断は lib(`otosata::*`)に置き、ここは呼び出しと後始末に徹する。

pub mod foreground;
pub mod instance;
pub mod log;
pub mod pane_window;
pub mod resident;
pub mod wheel_hook;

/// Rust の文字列を、Win32 が受け取る UTF-16 の NUL 終わりにする。
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 固定長の UTF-16 の欄(トレイのツールチップなど)へ、入るだけ写す。最後は必ず NUL。
pub fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for (slot, c) in dst.iter_mut().zip(s.encode_utf16()) {
        *slot = c;
        n += 1;
    }
    let end = n.min(dst.len().saturating_sub(1));
    dst[end] = 0;
}
