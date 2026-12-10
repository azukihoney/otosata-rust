//! 段階0.5 の試作⑥-b: 既定の出力先を切り替えて、元に戻す(非公開の IPolicyConfig)。
//!
//! 進めるのはキー操作(`Ctrl+Shift+8` で次へ、`Ctrl+Shift+0` で元に戻して終わる)。5 分で、元に戻して終わる。
//! 実行: `cargo run --example probe_device_switch -- Realtek`(引数は切り替え先の名前の一部)

use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, ERole, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, Result};

const RUN_FOR: Duration = Duration::from_secs(300);
const HOTKEY_NEXT: i32 = 1; // Ctrl+Shift+8
const HOTKEY_QUIT: i32 = 2; // Ctrl+Shift+0

/// IPolicyConfig の定義だけを入れておく小部屋(モジュール)。
/// 関数名を Windows のまま(GetMixFormat など)にするので、名前の書き方の注意をこの中だけ止める。
mod policy {
    #![allow(non_snake_case)]

    use std::ffi::c_void;

    use windows::Win32::Media::Audio::ERole;
    use windows::core::{HRESULT, IUnknown, PCWSTR};

    /// Windows に公開されていない、既定の出力先を決める窓口。SoundSwitch・EarTrumpet・pycaw と同じもの。
    /// 使うのは SetDefaultEndpoint だけだが、COM の窓口は「何番目の関数か」で呼ぶので、
    /// 前にある 10 個も順番どおりに並べておく必要がある(中身の型は使わないので、ポインタで済ませる)。
    #[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        fn GetMixFormat(&self, device: PCWSTR, format: *mut *mut c_void) -> HRESULT;
        fn GetDeviceFormat(
            &self,
            device: PCWSTR,
            default: i32,
            format: *mut *mut c_void,
        ) -> HRESULT;
        fn ResetDeviceFormat(&self, device: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(
            &self,
            device: PCWSTR,
            endpoint: *mut c_void,
            mix: *mut c_void,
        ) -> HRESULT;
        fn GetProcessingPeriod(
            &self,
            device: PCWSTR,
            default: i32,
            default_period: *mut i64,
            min_period: *mut i64,
        ) -> HRESULT;
        fn SetProcessingPeriod(&self, device: PCWSTR, period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, device: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn SetShareMode(&self, device: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn GetPropertyValue(
            &self,
            device: PCWSTR,
            key: *const c_void,
            value: *mut c_void,
        ) -> HRESULT;
        fn SetPropertyValue(
            &self,
            device: PCWSTR,
            key: *const c_void,
            value: *mut c_void,
        ) -> HRESULT;
        pub fn SetDefaultEndpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, device: PCWSTR, visible: i32) -> HRESULT;
    }
}
use policy::IPolicyConfig;

/// IPolicyConfig を作るための、クラスの ID(PolicyConfigClient)。
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Windows の「既定」には役割が3つある。Python 版と同じく、3つともまとめて切り替える。
const ROLES: [(ERole, &str); 3] = [
    (eConsole, "既定"),
    (eMultimedia, "マルチメディア"),
    (eCommunications, "通信"),
];

struct Device {
    id: String,
    name: String,
}

fn main() -> Result<()> {
    let wanted = std::env::args().nth(1).unwrap_or_default();
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let result = run(&wanted);
    unsafe { CoUninitialize() };
    result
}

fn run(wanted: &str) -> Result<()> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let devices = list_devices(&enumerator)?;
    let original = current_defaults(&enumerator)?;
    print_defaults(&devices, &original, "いま");

    let Some(target) = devices
        .iter()
        .find(|d| !wanted.is_empty() && d.name.contains(wanted) && d.id != original[0])
    else {
        println!("切り替え先が決まらない。引数に、いまの既定ではない出力先の名前の一部を書いて:");
        for d in &devices {
            println!("  {}", d.name);
        }
        return Ok(());
    };
    let policy: IPolicyConfig =
        unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)? };

    let mods = MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT;
    unsafe {
        RegisterHotKey(None, HOTKEY_NEXT, mods, 0x38)?; // 8
        RegisterHotKey(None, HOTKEY_QUIT, mods, 0x30)?; // 0
    }
    println!("Ctrl+Shift+8: 次へ / Ctrl+Shift+0: 元に戻して終わる(5 分で、元に戻して終わる)");
    println!("次: 「{}」へ切り替える", target.name);

    let start = Instant::now();
    let mut switched = false;
    while start.elapsed() < RUN_FOR {
        match wait_hotkey(Duration::from_millis(500)) {
            Some(HOTKEY_NEXT) if !switched => {
                for (role, _) in ROLES {
                    set_default(&policy, &target.id, role)?;
                }
                switched = true;
                print_defaults(&devices, &current_defaults(&enumerator)?, "切り替えた");
                println!("次: 元に戻す");
            }
            Some(HOTKEY_NEXT) | Some(HOTKEY_QUIT) => break,
            _ => {}
        }
    }

    // 役割ごとに元の出力先へ戻す(役割ごとに違う出力先だった場合も、そのとおりに戻る)。
    for ((role, _), id) in ROLES.iter().zip(&original) {
        set_default(&policy, id, *role)?;
    }
    let after = current_defaults(&enumerator)?;
    print_defaults(&devices, &after, "元に戻した");
    println!(
        "  元の出力先と{}",
        if after == original {
            "一致"
        } else {
            "違う"
        }
    );
    unsafe {
        let _ = UnregisterHotKey(None, HOTKEY_NEXT);
        let _ = UnregisterHotKey(None, HOTKEY_QUIT);
    }
    Ok(())
}

fn set_default(policy: &IPolicyConfig, id: &str, role: ERole) -> Result<()> {
    let id = HSTRING::from(id);
    unsafe { policy.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role).ok() }
}

/// 3つの役割それぞれの、いまの既定の出力先の ID。
fn current_defaults(enumerator: &IMMDeviceEnumerator) -> Result<Vec<String>> {
    ROLES
        .iter()
        .map(|(role, _)| unsafe { device_id(&enumerator.GetDefaultAudioEndpoint(eRender, *role)?) })
        .collect()
}

fn print_defaults(devices: &[Device], ids: &[String], label: &str) {
    println!("[{label}]");
    for ((_, role_name), id) in ROLES.iter().zip(ids) {
        let name = devices
            .iter()
            .find(|d| &d.id == id)
            .map_or(id.as_str(), |d| d.name.as_str());
        println!("  {role_name:<8} {name}");
    }
}

fn list_devices(enumerator: &IMMDeviceEnumerator) -> Result<Vec<Device>> {
    let mut out = Vec::new();
    unsafe {
        let collection = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..collection.GetCount()? {
            let device = collection.Item(i)?;
            out.push(Device {
                id: device_id(&device)?,
                name: friendly_name(&device).unwrap_or_default(),
            });
        }
    }
    Ok(out)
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
        std::thread::sleep(Duration::from_millis(20));
    }
}

unsafe fn device_id(device: &IMMDevice) -> Result<String> {
    unsafe {
        let raw: PWSTR = device.GetId()?;
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0 as _));
        Ok(text?)
    }
}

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
