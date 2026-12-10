//! 既定の出力先を切り替える、Windows に公開されていない COM の窓口(IPolicyConfig)。段階0.5 の試作⑥-b から移した。
//!
//! SoundSwitch・EarTrumpet・pycaw(Python 版)と同じもの。Windows の更新で変わりうるのは Python 版と同じ
//! (計画の「移しにくいところ」)。壊れたら切り替えは失敗として返し、常駐は落とさない
//! (ペインは「Windows のサウンド設定を開く」へ案内する)。

// 関数名を Windows のまま(GetMixFormat など)にするので、名前の書き方の注意をこの中だけ止める。
#![allow(non_snake_case)]

use std::ffi::c_void;

use windows::Win32::Media::Audio::{ERole, eCommunications, eConsole, eMultimedia};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, PCWSTR};

/// 使うのは SetDefaultEndpoint だけだが、COM の窓口は「何番目の関数か」で呼ぶので、
/// 前にある 10 個も順番どおりに並べておく必要がある(中身の型は使わないので、ポインタで済ませる)。
#[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn GetMixFormat(&self, device: PCWSTR, format: *mut *mut c_void) -> HRESULT;
    fn GetDeviceFormat(&self, device: PCWSTR, default: i32, format: *mut *mut c_void) -> HRESULT;
    fn ResetDeviceFormat(&self, device: PCWSTR) -> HRESULT;
    fn SetDeviceFormat(&self, device: PCWSTR, endpoint: *mut c_void, mix: *mut c_void) -> HRESULT;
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
    fn GetPropertyValue(&self, device: PCWSTR, key: *const c_void, value: *mut c_void) -> HRESULT;
    fn SetPropertyValue(&self, device: PCWSTR, key: *const c_void, value: *mut c_void) -> HRESULT;
    fn SetDefaultEndpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
    fn SetEndpointVisibility(&self, device: PCWSTR, visible: i32) -> HRESULT;
}

/// IPolicyConfig を作るための、クラスの ID(PolicyConfigClient)。
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Windows の「既定」の3つの役割(既定・マルチメディア・通信)を、まとめてこの機器にする(Python 版と同じ)。
/// 呼んだスレッドで COM が始まっていること(音声ワーカーのスレッド)。窓口は呼ぶたびに作って、その場で捨てる。
pub fn set_default_endpoint(id: &str) -> windows::core::Result<()> {
    let policy: IPolicyConfig =
        unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)? };
    let id = HSTRING::from(id);
    for role in [eConsole, eMultimedia, eCommunications] {
        unsafe { policy.SetDefaultEndpoint(PCWSTR(id.as_ptr()), role).ok()? };
    }
    Ok(())
}
