//! ログ。exe と同じフォルダの `logs\otosata.log` に足していく(Python 版の `logs/otosata.log` と同じ形の行)。
//! 書けなくても常駐は続ける(Python 版の `setup_logging` と同じ)。

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use windows::Win32::System::SystemInformation::GetLocalTime;

static LOG: OnceLock<Mutex<File>> = OnceLock::new();

/// ログのファイルを開く。2回目以降は何もしない。
pub fn init(dir: &Path) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let Ok(file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("otosata.log"))
    else {
        return;
    };
    let _ = LOG.set(Mutex::new(file));
}

pub fn info(msg: &str) {
    write("INFO", msg);
}

pub fn warn(msg: &str) {
    write("WARNING", msg);
}

fn write(level: &str, msg: &str) {
    let Some(file) = LOG.get() else { return };
    let t = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02},{:03} {level} {msg}\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    );
    // ほかのスレッドが書いている途中で落ちても(毒入りの Mutex)、ログは書き続ける。
    let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
    let _ = file.write_all(line.as_bytes());
}
