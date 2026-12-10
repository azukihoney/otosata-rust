//! 段階0.5 の試作1・2・3(読むだけ): 音声セッション・音量・ミュート・ピークメーター・出力先の一覧。
//!
//! 何も書き換えない。Python 版の同じ値(`tools/probe_audio_py.py` 相当)と並べて比べるためのもの。
//! 実行: `cargo run --example probe_audio`

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, S_OK};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE, IAudioSessionControl2,
    IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{Interface, PWSTR, Result};

fn main() -> Result<()> {
    // COM はスレッドごとに「使います」と宣言してから使う。Otosata では音声ワーカーのスレッドがこれをする。
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let result = run();
    unsafe { CoUninitialize() };
    result
}

fn run() -> Result<()> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let default = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)? };
    let default_id = device_id(&default)?;

    println!("== 出力先(有効なもの)");
    let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)? };
    for i in 0..unsafe { collection.GetCount()? } {
        let device = unsafe { collection.Item(i)? };
        let id = device_id(&device)?;
        let mark = if id == default_id { "*" } else { " " };
        println!(
            "{mark} {}  [{id}]",
            friendly_name(&device).unwrap_or_default()
        );
    }

    println!("\n== 全体(既定の出力先)");
    let endpoint: IAudioEndpointVolume = unsafe { default.Activate(CLSCTX_ALL, None)? };
    let master_meter: IAudioMeterInformation = unsafe { default.Activate(CLSCTX_ALL, None)? };
    unsafe {
        println!(
            "volume={:.2} muted={} peak={:.3}",
            endpoint.GetMasterVolumeLevelScalar()?,
            endpoint.GetMute()?.as_bool(),
            master_meter.GetPeakValue()?
        );
    }

    println!("\n== 音声セッション(既定の出力先)");
    let manager: IAudioSessionManager2 = unsafe { default.Activate(CLSCTX_ALL, None)? };
    let sessions = unsafe { manager.GetSessionEnumerator()? };
    for i in 0..unsafe { sessions.GetCount()? } {
        let control = unsafe { sessions.GetSession(i)? };
        // 同じ COM オブジェクトを、別の窓口(interface)として見直す。Python の QueryInterface。
        let control2: IAudioSessionControl2 = control.cast()?;
        let volume: ISimpleAudioVolume = control.cast()?;
        let meter: IAudioMeterInformation = control.cast()?;

        let state = unsafe { control.GetState()? };
        if state == AudioSessionStateExpired {
            continue;
        }
        let pid = unsafe { control2.GetProcessId() }.unwrap_or(0);
        let system = unsafe { control2.IsSystemSoundsSession() } == S_OK;
        let exe = if system {
            "(システム音)".to_owned()
        } else {
            process_path(pid).unwrap_or_else(|| "(読めない)".to_owned())
        };
        unsafe {
            println!(
                "pid={pid:<6} active={:<5} volume={:.2} muted={:<5} peak={:.3}  {exe}",
                state == AudioSessionStateActive,
                volume.GetMasterVolume()?,
                volume.GetMute()?.as_bool(),
                meter.GetPeakValue()?,
            );
        }
    }
    Ok(())
}

/// 機器の ID。Windows が確保した文字列なので、写し取ってから CoTaskMemFree で返す。
fn device_id(device: &IMMDevice) -> Result<String> {
    unsafe {
        let raw: PWSTR = device.GetId()?;
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0 as _));
        Ok(text?)
    }
}

/// 機器の表示名(「スピーカー (Realtek …)」など)。
fn friendly_name(device: &IMMDevice) -> Result<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ)?;
        let value = store.GetValue(&PKEY_Device_FriendlyName)?;
        let raw = PropVariantToStringAlloc(&value)?;
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0 as _));
        Ok(text?)
    }
}

/// PID から exe のフルパス。守られたプロセスなどで読めなければ None。
fn process_path(pid: u32) -> Option<String> {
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
