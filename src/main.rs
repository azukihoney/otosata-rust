//! Otosata (Rust) の入口。段階1a-1: 常駐の土台(二重起動の防止・`--toggle` / `--quit`・トレイ・ホットキー)。
//!
//! 起動の流れ:
//! 1. 引数を読む(`otosata::cli::parse_args`)。
//! 2. 名前付きミューテックスで、自分が最初の1つかを確かめる。
//! 3. 最初でなければ、常駐へ命令を1回送って終わる。最初なら、引数なしのときだけ常駐を始める。
//!
//! 終了コードは `otosata::cli` の `EXIT_*`(常駐がいない `--toggle` / `--quit` は Python 版と同じ 1)。

// コンソールの窓を出さない(Python 版の .pyw と同じ)。
#![windows_subsystem = "windows"]

mod win;

use std::path::PathBuf;
use std::process::ExitCode;

use otosata::cli::{
    EXIT_BAD_ARGS, EXIT_START_FAILED, Lookup, Outcome, outcome, parse_args, remote_command,
};
use otosata::settings::Settings;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

fn main() -> ExitCode {
    let dir = exe_dir();
    win::log::init(&dir.join("logs"));

    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            win::log::warn(&format!("bad args: {e}"));
            return ExitCode::from(EXIT_BAD_ARGS);
        }
    };
    let request = args.request;

    let guard = match win::instance::acquire() {
        Ok(g) => g,
        Err(e) => {
            win::log::warn(&format!("mutex failed: {e}"));
            return ExitCode::from(EXIT_START_FAILED);
        }
    };
    let lookup = match guard {
        Some(_) => Lookup::NotRunning,
        None => win::instance::send(remote_command(request)),
    };
    match outcome(request, lookup) {
        Outcome::Exit(code) => {
            if lookup != Lookup::NotRunning {
                win::log::info(&format!(
                    "second launch {request:?}: {lookup:?} -> exit {code}"
                ));
            }
            // guard(持っていれば)はここで閉じる。
            ExitCode::from(code)
        }
        Outcome::Resident => {
            unsafe {
                // 拡大率の違うモニタごとに、本当の DPI で描く(Windows に引き伸ばさせない)。
                let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            }
            let settings = Settings::load(dir.join("data").join("settings.json"));
            win::log::info(&format!("settings {settings:?}"));
            let code = win::resident::run(args.demo, settings);
            drop(guard); // 常駐が終わるまでミューテックスを持ち続ける
            ExitCode::from(code)
        }
    }
}

/// exe のあるフォルダ。設定は `data\settings.json`、ログは `logs\otosata.log`(Python 版の設定・ログとは別)。
fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}
