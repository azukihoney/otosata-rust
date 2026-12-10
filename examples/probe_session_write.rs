//! 段階0.5 の試作⑥-a: アプリ1つの音量とミュートを書き換えて、元に戻す。
//!
//! 進めるのはキー操作(`Ctrl+Shift+8` で次へ、`Ctrl+Shift+0` で元に戻して終わる)。5 分で、元に戻して終わる。
//! 実行: `cargo run --example probe_session_write -- mpv.exe 10`
//! (1つ目は exe の名前。省くと mpv.exe。2つ目は下げる先の音量 %。省くと 10)

use std::time::{Duration, Instant};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    ISimpleAudioVolume, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY};
use windows::core::{Interface, PWSTR, Result};

const RUN_FOR: Duration = Duration::from_secs(300);
const HOTKEY_NEXT: i32 = 1; // Ctrl+Shift+8
const HOTKEY_QUIT: i32 = 2; // Ctrl+Shift+0
const DEFAULT_TEST_PERCENT: f32 = 10.0;

/// 対象のアプリの音声セッション1つ分と、書き換える前の値。
struct Target {
    pid: u32,
    volume: ISimpleAudioVolume,
    original_volume: f32,
    original_mute: bool,
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let exe_name = args.next().unwrap_or_else(|| "mpv.exe".to_owned());
    // 数として読めない・0〜100 の外なら既定の 10%。
    let percent = args
        .next()
        .and_then(|a| a.parse::<f32>().ok())
        .filter(|p| (0.0..=100.0).contains(p))
        .unwrap_or(DEFAULT_TEST_PERCENT);
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let result = run(&exe_name, percent / 100.0);
    unsafe { CoUninitialize() };
    result
}

fn run(exe_name: &str, test_volume: f32) -> Result<()> {
    let targets = find_targets(exe_name)?;
    if targets.is_empty() {
        println!("{exe_name} の音声セッションが見つからない。鳴らしてから、もう一度動かして");
        return Ok(());
    }
    println!("{exe_name} の音声セッション {} 件:", targets.len());
    print_values(&targets, "いま")?;

    let mods = MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT;
    unsafe {
        RegisterHotKey(None, HOTKEY_NEXT, mods, 0x38)?; // 8
        RegisterHotKey(None, HOTKEY_QUIT, mods, 0x30)?; // 0
    }
    println!("Ctrl+Shift+8: 次へ / Ctrl+Shift+0: 元に戻して終わる(5 分で、元に戻して終わる)");
    println!("次: 音量を {:.0}% にする", test_volume * 100.0);

    let mut step = 0;
    let start = Instant::now();
    while start.elapsed() < RUN_FOR {
        match wait_hotkey(Duration::from_millis(500)) {
            Some(HOTKEY_NEXT) => {
                step += 1;
                match step {
                    1 => {
                        for t in &targets {
                            unsafe { t.volume.SetMasterVolume(test_volume, std::ptr::null())? };
                        }
                        print_values(&targets, "音量を変えた")?;
                        println!("次: ミュートにする");
                    }
                    2 => {
                        for t in &targets {
                            unsafe { t.volume.SetMute(true, std::ptr::null())? };
                        }
                        print_values(&targets, "ミュートにした")?;
                        println!("次: 元に戻す");
                    }
                    _ => break,
                }
            }
            Some(HOTKEY_QUIT) => break,
            _ => {}
        }
    }
    restore(&targets)?;
    unsafe {
        let _ = UnregisterHotKey(None, HOTKEY_NEXT);
        let _ = UnregisterHotKey(None, HOTKEY_QUIT);
    }
    Ok(())
}

/// 元の音量とミュートに戻し、読み直して一致を確かめる。
fn restore(targets: &[Target]) -> Result<()> {
    for t in targets {
        unsafe {
            t.volume
                .SetMasterVolume(t.original_volume, std::ptr::null())?;
            t.volume.SetMute(t.original_mute, std::ptr::null())?;
        }
    }
    print_values(targets, "元に戻した")?;
    for t in targets {
        let (volume, mute) =
            unsafe { (t.volume.GetMasterVolume()?, t.volume.GetMute()?.as_bool()) };
        let same = (volume - t.original_volume).abs() < 0.005 && mute == t.original_mute;
        println!(
            "  pid={} は元の値と{}",
            t.pid,
            if same { "一致" } else { "違う" }
        );
    }
    Ok(())
}

fn print_values(targets: &[Target], label: &str) -> Result<()> {
    println!("[{label}]");
    for t in targets {
        let (volume, mute) =
            unsafe { (t.volume.GetMasterVolume()?, t.volume.GetMute()?.as_bool()) };
        println!(
            "  pid={:<6} 音量 {:>3.0}%  ミュート {mute}",
            t.pid,
            volume * 100.0
        );
    }
    Ok(())
}

/// ホットキーを最長 timeout まで待つ。来なければ None。
fn wait_hotkey(timeout: Duration) -> Option<i32> {
    let deadline = Instant::now() + timeout;
    loop {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_HOTKEY {
                return Some(msg.wParam.0 as i32);
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        // 少し眠ってから、もう一度見る(WaitMessage で待つと、キーが来ない限り期限を見に起きられない)。
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 既定の出力先で、exe の名前が一致する音声セッションを全部集める。
fn find_targets(exe_name: &str) -> Result<Vec<Target>> {
    let mut out = Vec::new();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for i in 0..sessions.GetCount()? {
            let control = sessions.GetSession(i)?;
            if control.GetState()? == AudioSessionStateExpired {
                continue;
            }
            let control2: IAudioSessionControl2 = control.cast()?;
            let pid = control2.GetProcessId().unwrap_or(0);
            let matches = process_path(pid).is_some_and(|path| {
                path.rsplit('\\')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(exe_name))
            });
            if !matches {
                continue;
            }
            let volume: ISimpleAudioVolume = control.cast()?;
            out.push(Target {
                pid,
                original_volume: volume.GetMasterVolume()?,
                original_mute: volume.GetMute()?.as_bool(),
                volume,
            });
        }
    }
    Ok(out)
}

fn process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        ok.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}
