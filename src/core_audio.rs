//! 本物の Core Audio の Backend(段階1a-2)。Python 版 `audio.py` の `CoreAudioBackend`(pycaw)。
//!
//! ここは Win32・COM の境界。unsafe はこのファイルに集め、COM の参照の持ち主をはっきりさせる:
//! - **全部の COM の参照は `CoreAudioBackend` が持つ。** 作るのも捨てるのも音声ワーカーのスレッド
//!   (`new()` で COM を初期化し、`close()` で参照を全部捨ててから COM を終える)。
//! - `CoreAudioBackend` は `Send` ではない(COM の参照を持つため)。ワーカーのスレッドの外へは出られない。
//!
//! 書き込む先の名前(token)は「出力先 ID \0 InstanceIdentifier \0 通し番号」。同じ InstanceIdentifier でも、
//! 前のセッションが Expired になっていれば新しい番号にする(11/21 PC-A: 戻ってきた機器で同じ識別子のセッションが
//! 作り直された件。SPEC §9)。

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, E_INVALIDARG, HANDLE, S_OK};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE, IAudioSessionControl,
    IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
    ISimpleAudioVolume, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::core::{HSTRING, Interface, PWSTR};

use crate::audio::{
    AudioFrame, Device, Master, RawSession, SessionValue, clamp01, group_key, group_sessions,
};
use crate::audio_worker::{Backend, MasterWrite};
use crate::session_book::{Entry, SessionBook, SessionHandle};

mod policy;

type WinResult<T> = windows::core::Result<T>;

/// 全体の音量を書いてよいか(Python 版の `set_master_for` の判断)。手元の全体の口(`cached`)が、要求を作ったときの
/// 出力先のもので、今の既定もその出力先のときだけ。途中で既定が替わっても、新しい既定の機器へ書き直さない。
fn master_write_allowed(cached: Option<&str>, endpoint: &str, default_now: &str) -> bool {
    cached == Some(endpoint) && default_now == endpoint
}

/// 終わったプロセスのセッションなら true(並べない)。Windows はそれを「停止中」のまま残すことがある
/// (11/21 PC-A の steam)。そのときは、番号の使い回しに備えて、その番号の覚え(exe の名前など)も捨てる。
/// システム音と pid 0 は確かめない。`alive` は本番では `process_alive`(テストで差し替える)。
fn skip_exited<V>(
    cache: &mut HashMap<u32, V>,
    pid: u32,
    is_system: bool,
    alive: impl FnOnce(u32) -> bool,
) -> bool {
    if is_system || pid == 0 || alive(pid) {
        return false;
    }
    cache.remove(&pid);
    true
}

/// 1つのセッションの COM の参照(帳簿 `SessionBook` の中に置く)。
struct ComSession {
    control: IAudioSessionControl,
    volume: ISimpleAudioVolume,
}

impl SessionHandle for ComSession {
    fn is_expired(&self) -> Result<bool, String> {
        let state = unsafe { self.control.GetState() }.map_err(|e| e.to_string())?;
        Ok(state == AudioSessionStateExpired)
    }

    fn muted(&self) -> Result<bool, String> {
        unsafe { self.volume.GetMute() }
            .map(|m| m.as_bool())
            .map_err(|e| e.to_string())
    }

    fn set_muted(&self, muted: bool) -> Result<(), String> {
        unsafe { self.volume.SetMute(muted, std::ptr::null()) }.map_err(|e| e.to_string())
    }

    fn set_volume(&self, volume: f32) -> Result<(), String> {
        unsafe { self.volume.SetMasterVolume(volume, std::ptr::null()) }.map_err(|e| e.to_string())
    }
}

/// 既定の出力機器の、全体の音量と計測の口。既定が変わったときだけ作り直す(名前の読み取りが少し重いため)。
struct MasterDevice {
    id: String,
    name: String,
    volume: IAudioEndpointVolume,
    meter: Option<IAudioMeterInformation>,
}

/// プロセスから読んだもの(pid ごとに覚える)。
#[derive(Clone, Default)]
struct ProcInfo {
    exe: String,
    name: String,
    description: String,
    aumid: String,
}

pub struct CoreAudioBackend {
    /// `close()` で None にする(COM を終える前に、参照を全部捨てるため)。
    enumerator: Option<IMMDeviceEnumerator>,
    /// token と、その寿命の帳簿(段階2c で `session_book.rs` へ出した)。
    book: SessionBook<ComSession>,
    /// 行の key → そのセッションたちのメーター。
    meters: Vec<(String, IAudioMeterInformation)>,
    proc_cache: HashMap<u32, ProcInfo>,
    master: Option<MasterDevice>,
    com_initialized: bool,
}

impl CoreAudioBackend {
    /// 呼んだスレッドで COM を始めて、機器の一覧の口を作る。音声ワーカーのスレッドから呼ぶこと。
    pub fn new() -> Result<Self, String> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| format!("CoInitializeEx: {e}"))?;
        let mut backend = CoreAudioBackend {
            enumerator: None,
            book: SessionBook::new(),
            meters: Vec::new(),
            proc_cache: HashMap::new(),
            master: None,
            com_initialized: true,
        };
        // 失敗したら backend が Drop され、そこで COM を終える。
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
        backend.enumerator = Some(enumerator);
        Ok(backend)
    }

    fn enumerator(&self) -> WinResult<&IMMDeviceEnumerator> {
        self.enumerator
            .as_ref()
            .ok_or_else(|| windows::core::Error::from(E_INVALIDARG))
    }

    fn default_device(&self) -> WinResult<IMMDevice> {
        unsafe {
            self.enumerator()?
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
        }
    }

    fn proc_info(&mut self, pid: u32) -> ProcInfo {
        if let Some(info) = self.proc_cache.get(&pid) {
            return info.clone();
        }
        let exe = process_path(pid).unwrap_or_default();
        let info = ProcInfo {
            name: exe.rsplit('\\').next().unwrap_or_default().to_owned(),
            description: if exe.is_empty() {
                String::new()
            } else {
                file_description(&exe)
            },
            aumid: package_aumid(pid),
            exe,
        };
        self.proc_cache.insert(pid, info.clone());
        info
    }

    /// 既定の出力機器の全体の口。既定が替わっていたら作り直す。
    fn master_device(&mut self) -> WinResult<&MasterDevice> {
        let device = self.default_device()?;
        let id = device_id(&device)?;
        if self.master.as_ref().is_none_or(|m| m.id != id) {
            let volume: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None)? };
            // 計測が取れなくても、音量は出す。
            let meter: Option<IAudioMeterInformation> =
                unsafe { device.Activate(CLSCTX_ALL, None) }.ok();
            let name = friendly_name(&device).unwrap_or_else(|_| "出力".to_owned());
            self.master = Some(MasterDevice {
                id,
                name,
                volume,
                meter,
            });
        }
        Ok(self.master.as_ref().expect("set above"))
    }

    fn read_master(&mut self) -> Option<Master> {
        let read = |m: &MasterDevice| -> WinResult<Master> {
            Ok(Master {
                device_id: m.id.clone(),
                device_name: m.name.clone(),
                volume: unsafe { m.volume.GetMasterVolumeLevelScalar()? },
                muted: unsafe { m.volume.GetMute()? }.as_bool(),
            })
        };
        match self.master_device().and_then(read) {
            Ok(m) => Some(m),
            Err(_) => {
                self.master = None; // 出力機器が無い・抜かれた直後
                None
            }
        }
    }

    /// 1つのセッションを読む。`Ok(None)` は「並べない」(Expired・終わったプロセス)。
    /// `Err` は「途中で消えた・読めない」で、呼び出し元は飛ばして続ける。
    fn read_session(
        &mut self,
        endpoint: &str,
        control: IAudioSessionControl,
    ) -> WinResult<Option<(RawSession, SessionValue, Option<IAudioMeterInformation>)>> {
        let control2: IAudioSessionControl2 = control.cast()?;
        let state = unsafe { control.GetState()? };
        if state == AudioSessionStateExpired {
            return Ok(None);
        }
        let is_system = unsafe { control2.IsSystemSoundsSession() } == S_OK;
        let pid = unsafe { control2.GetProcessId() }.unwrap_or(0);
        if skip_exited(&mut self.proc_cache, pid, is_system, process_alive) {
            return Ok(None);
        }
        let volume: ISimpleAudioVolume = control.cast()?;
        let info = if is_system || pid == 0 {
            ProcInfo::default()
        } else {
            self.proc_info(pid)
        };
        let raw = RawSession {
            is_system,
            pid,
            exe: info.exe,
            proc_name: info.name,
            description: info.description,
            active: state == AudioSessionStateActive,
            volume: unsafe { volume.GetMasterVolume()? },
            muted: unsafe { volume.GetMute()? }.as_bool(),
            aumid: info.aumid,
        };
        let instance = format!(
            "{endpoint}\0{}",
            take_co_string(unsafe { control2.GetSessionInstanceIdentifier()? })?
        );
        // 系統が分からなければ空(通常の操作だけ許し、段階2の引継ぎには使わない)。
        let identifier = unsafe { control2.GetSessionIdentifier() }
            .and_then(take_co_string)
            .unwrap_or_default();
        let meter: Option<IAudioMeterInformation> = control.cast().ok();
        let key = group_key(&raw);
        let entry = Entry {
            key: key.clone(),
            identifier: identifier.clone(),
            handle: ComSession { control, volume },
        };
        let token = self
            .book
            .remember(instance, entry)
            .map_err(|_| windows::core::Error::from(E_INVALIDARG))?;
        let value = SessionValue {
            token,
            key,
            muted: raw.muted,
            identifier,
        };
        Ok(Some((raw, value, meter)))
    }

    fn capture_inner(&mut self) -> Result<AudioFrame, String> {
        let device = match self.default_device() {
            Ok(d) => d,
            Err(e) => {
                // 既定が取れないとき: 機器が本当に0件なら「出力先なし」。機器はあるのに取れないなら失敗
                // (「機器0件」に見せない)。
                if !self.read_devices()?.is_empty() {
                    return Err(format!("default endpoint: {e}"));
                }
                self.meters.clear();
                self.book.set_live(Vec::new());
                return Ok(AudioFrame {
                    complete: true,
                    ..AudioFrame::default()
                });
            }
        };
        let endpoint = device_id(&device).map_err(|e| e.to_string())?;
        // 列挙で同じ InstanceIdentifier の参照を上書きする前に、消滅を記録しておく。
        self.book.probe_known(); // 読めなくても消滅とはしない
        let manager: IAudioSessionManager2 =
            unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|e| e.to_string())?;
        let list = unsafe { manager.GetSessionEnumerator() }.map_err(|e| e.to_string())?;
        let count = unsafe { list.GetCount() }.map_err(|e| e.to_string())?;
        let mut complete = true;
        let mut raws = Vec::new();
        let mut values = Vec::new();
        let mut meters = Vec::new();
        for i in 0..count {
            // 1つ読めなくても(列挙の途中で消えた など)、そのセッションだけ飛ばして続ける。
            let read = unsafe { list.GetSession(i) }
                .and_then(|control| self.read_session(&endpoint, control));
            match read {
                Ok(Some((raw, value, meter))) => {
                    if let Some(m) = meter {
                        meters.push((value.key.clone(), m)); // メーターが取れなくても行は消さない
                    }
                    raws.push(raw);
                    values.push(value);
                }
                Ok(None) => {}
                Err(_) => complete = false,
            }
        }
        let now = self
            .default_device()
            .and_then(|d| device_id(&d))
            .map_err(|e| e.to_string())?;
        if now != endpoint {
            return Err("output changed during enumeration".to_owned());
        }
        self.meters = meters;
        self.book.set_live(values.clone());
        let master = self.read_master();
        if master.as_ref().is_none_or(|m| m.device_id != endpoint) {
            return Err("output changed during capture".to_owned());
        }
        Ok(AudioFrame {
            endpoint,
            apps: group_sessions(&raws),
            master,
            sessions: values,
            complete,
        })
    }

    /// 参照を全部捨てる。COM を終える前に必ず呼ぶ。
    fn release_all(&mut self) {
        self.book.clear();
        self.meters.clear();
        self.master = None;
        self.enumerator = None;
    }
}

impl Backend for CoreAudioBackend {
    fn capture(&mut self) -> Result<AudioFrame, String> {
        self.capture_inner()
    }

    fn session_value(&mut self, token: &str) -> Result<Option<SessionValue>, String> {
        self.book.session_value(token)
    }

    fn set_session_volume(&mut self, token: &str, volume: f32) -> Result<bool, String> {
        self.book.set_volume(token, volume)
    }

    fn set_session_mute(&mut self, token: &str, muted: bool) -> Result<bool, String> {
        self.book.set_mute(token, muted)
    }

    fn set_master(&mut self, endpoint: &str, write: MasterWrite) -> Result<bool, String> {
        let default_now = self
            .default_device()
            .and_then(|d| device_id(&d))
            .map_err(|e| e.to_string())?;
        let cached = self.master.as_ref().map(|m| m.id.as_str());
        if !master_write_allowed(cached, endpoint, &default_now) {
            return Ok(false);
        }
        let volume = &self.master.as_ref().expect("checked above").volume;
        match write {
            MasterWrite::Volume(v) => unsafe {
                volume.SetMasterVolumeLevelScalar(clamp01(v), std::ptr::null())
            },
            MasterWrite::Mute(m) => unsafe { volume.SetMute(m, std::ptr::null()) },
        }
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    fn set_default_device(&mut self, id: &str) -> Result<bool, String> {
        // 非公開の窓口が壊れていても、常駐は落とさず「切り替えられなかった」と返す。
        if policy::set_default_endpoint(id).is_err() {
            return Ok(false);
        }
        // セッションは新しい出力機器へ移る。全体の口とメーターは次の取得で作り直す。
        self.master = None;
        self.meters.clear();
        Ok(true)
    }

    fn read_devices(&mut self) -> Result<Vec<Device>, String> {
        let run = || -> WinResult<Vec<Device>> {
            let enumerator = self.enumerator()?;
            let list = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)? };
            let count = unsafe { list.GetCount()? };
            if count == 0 {
                return Ok(Vec::new()); // 本当に0件(取得の失敗とは区別する)
            }
            let default_id = self
                .default_device()
                .and_then(|d| device_id(&d))
                .unwrap_or_default();
            let mut out = Vec::new();
            for i in 0..count {
                let device = unsafe { list.Item(i)? };
                let id = device_id(&device)?;
                let name = friendly_name(&device).unwrap_or_else(|_| id.clone());
                out.push(Device {
                    is_default: id == default_id,
                    id,
                    name,
                });
            }
            Ok(out)
        };
        run().map_err(|e| e.to_string())
    }

    fn peaks(&mut self) -> Result<(HashMap<String, f32>, f32), String> {
        let mut out: HashMap<String, f32> = HashMap::new();
        for (key, meter) in &self.meters {
            // 消えたセッションのメーターは 0 として扱う。
            let level = unsafe { meter.GetPeakValue() }.unwrap_or(0.0);
            let best = out.entry(key.clone()).or_insert(0.0);
            *best = best.max(level);
        }
        let master = self
            .master
            .as_ref()
            .and_then(|m| m.meter.as_ref())
            .and_then(|m| unsafe { m.GetPeakValue() }.ok())
            .unwrap_or(0.0);
        Ok((out, master))
    }

    fn release_unused(&mut self, owned: &HashSet<String>) {
        self.book.release_unused(owned);
    }

    fn close(&mut self) -> Result<(), String> {
        self.release_all();
        if self.com_initialized {
            self.com_initialized = false;
            unsafe { CoUninitialize() };
        }
        Ok(())
    }
}

impl Drop for CoreAudioBackend {
    /// `close()` を呼ばずに捨てられたとき(作る途中の失敗など)も、参照を捨ててから COM を終える。
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// Windows が確保した文字列を写し取って、CoTaskMemFree で返す。
fn take_co_string(raw: PWSTR) -> WinResult<String> {
    if raw.is_null() {
        return Ok(String::new());
    }
    unsafe {
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const c_void));
        text.map_err(|_| windows::core::Error::from(E_INVALIDARG))
    }
}

fn device_id(device: &IMMDevice) -> WinResult<String> {
    take_co_string(unsafe { device.GetId()? })
}

fn friendly_name(device: &IMMDevice) -> WinResult<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ)?;
        let value = store.GetValue(&PKEY_Device_FriendlyName)?;
        take_co_string(PropVariantToStringAlloc(&value)?)
    }
}

/// プロセスのハンドル。Drop で閉じる。
struct ProcessHandle(HANDLE);

impl ProcessHandle {
    fn open(pid: u32) -> WinResult<Self> {
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map(ProcessHandle)
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// プロセスがまだ動いているか。守られていて開けないプロセスは「動いている」とみなす。
fn process_alive(pid: u32) -> bool {
    const STILL_ACTIVE: u32 = 259;
    match ProcessHandle::open(pid) {
        Ok(h) => {
            let mut code = 0u32;
            unsafe { GetExitCodeProcess(h.0, &mut code) }.is_err() || code == STILL_ACTIVE
        }
        // 番号のプロセスが無いときは「引数が違う」になる。それ以外(権限など)は動いている。
        Err(e) => e.code() != E_INVALIDARG,
    }
}

/// PID から exe のフルパス。守られたプロセスなどで読めなければ None。
fn process_path(pid: u32) -> Option<String> {
    let h = ProcessHandle::open(pid).ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            .ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// exe の版情報の FileDescription。無ければ空。
fn file_description(path: &str) -> String {
    let path = HSTRING::from(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return String::new();
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(&path, None, size, buf.as_mut_ptr() as *mut c_void).is_err() {
            return String::new();
        }
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let ok = VerQueryValueW(
            buf.as_ptr() as *const c_void,
            &HSTRING::from("\\VarFileInfo\\Translation"),
            &mut ptr,
            &mut len,
        );
        if !ok.as_bool() || len < 4 || ptr.is_null() {
            return String::new();
        }
        let pair = std::slice::from_raw_parts(ptr as *const u16, 2);
        let key = format!(
            "\\StringFileInfo\\{:04x}{:04x}\\FileDescription",
            pair[0], pair[1]
        );
        let ok = VerQueryValueW(
            buf.as_ptr() as *const c_void,
            &HSTRING::from(key),
            &mut ptr,
            &mut len,
        );
        if !ok.as_bool() || len == 0 || ptr.is_null() {
            return String::new();
        }
        let text = std::slice::from_raw_parts(ptr as *const u16, len as usize);
        String::from_utf16_lossy(text)
            .trim_end_matches('\0')
            .trim()
            .to_owned()
    }
}

/// Store アプリ(パッケージ)のプロセスの AppUserModelId。パッケージでなければ空(段階1e の SMTC の結び付け用)。
fn package_aumid(pid: u32) -> String {
    let Ok(h) = ProcessHandle::open(pid) else {
        return String::new();
    };
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    let err = unsafe { GetApplicationUserModelId(h.0, &mut len, Some(PWSTR(buf.as_mut_ptr()))) };
    if err.0 != 0 {
        return String::new(); // APPMODEL_ERROR_NO_APPLICATION など
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    // test_audio_worker.CoreIdentityTest.test_master_command_never_rebinds_to_new_default
    #[test]
    fn core_identity_master_command_never_rebinds_to_new_default() {
        // 手元の口は古い機器のもの、今の既定は新しい機器: 古い機器への要求は書かない(新しい機器へも書かない)。
        assert!(!master_write_allowed(Some("old"), "old", "new"));
        assert!(!master_write_allowed(Some("new"), "old", "new"));
        assert!(!master_write_allowed(None, "old", "old")); // 口がまだ無い(抜かれた直後など)
        assert!(master_write_allowed(Some("old"), "old", "old"));
    }

    // test_open_regroup.DeadProcessTest.test_session_of_exited_process_is_not_listed
    #[test]
    fn dead_process_session_of_exited_process_is_not_listed() {
        let mut cache = HashMap::from([(10u32, "app10"), (20, "app20")]);
        let alive = |pid: u32| pid == 10;
        assert!(!skip_exited(&mut cache, 10, false, alive));
        assert!(skip_exited(&mut cache, 20, false, alive));
        assert!(cache.contains_key(&10));
        assert!(!cache.contains_key(&20));
    }

    // test_open_regroup.DeadProcessTest.test_reused_pid_is_named_again
    #[test]
    fn dead_process_reused_pid_is_named_again() {
        // 終わったと分かった番号の覚えを捨てる: 次に同じ番号で現れたプロセスを steam と呼ばない。
        let mut cache = HashMap::from([(20u32, "steam.exe")]);
        assert!(skip_exited(&mut cache, 20, false, |_| false));
        assert!(cache.is_empty());
    }

    // test_open_regroup.DeadProcessTest.test_living_inactive_session_is_listed
    #[test]
    fn dead_process_living_inactive_session_is_listed() {
        let mut cache: HashMap<u32, &str> = HashMap::new();
        assert!(!skip_exited(&mut cache, 30, false, |_| true));
        // システム音と pid 0 は、プロセスを確かめない(確かめたら落ちる、を偽で見る)。
        assert!(!skip_exited(&mut cache, 0, false, |_| panic!("pid 0")));
        assert!(!skip_exited(&mut cache, 4, true, |_| panic!("system")));
    }
}
