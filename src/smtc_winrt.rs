//! SMTC の本物の窓口(段階1e-2)。`smtc.rs` の `SmtcManager`・`SmtcSession` を WinRT で作る。
//!
//! - ワーカーのスレッドで作って使う(WinRT は MTA で初期化する)。
//! - WinRT の「あとで結果が届く」約束(IAsyncOperation)は、期限つきで待つ(`wait`)。期限を過ぎたら取り消して
//!   "timeout" を返す。段階0.5 の試作は `.join()`(いつまでも待つ)だった。

use std::time::{Duration, Instant};

use windows::Foundation::{AsyncStatus, IAsyncOperation};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use crate::smtc::{
    CALL_TIMEOUT, ManagerFactory, PROPS_TIMEOUT, SmtcManager, SmtcSession, Timeline,
};

/// ワーカーのスレッドの中で呼ぶ: WinRT を初期化して、窓口を作る関数を返す。
pub fn factory() -> ManagerFactory {
    // 失敗(すでに別の形で初期化済みなど)しても続ける。作れなければ、読むときに Err になる。
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    Box::new(|| {
        let op = Manager::RequestAsync().map_err(|e| e.to_string())?;
        let manager = wait(&op, CALL_TIMEOUT)?;
        Ok(Box::new(WinRtManager(manager)) as Box<dyn SmtcManager>)
    })
}

/// 約束を期限つきで待つ。5ms ごとに状態を見る。期限を過ぎたら取り消して "timeout"。
fn wait<T: windows_core::RuntimeType + 'static>(
    op: &IAsyncOperation<T>,
    timeout: Duration,
) -> Result<T, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match op.Status().map_err(|e| e.to_string())? {
            AsyncStatus::Completed => return op.GetResults().map_err(|e| e.to_string()),
            AsyncStatus::Started => {}
            _ => return Err("failed".to_owned()), // 取り消された・エラー
        }
        if Instant::now() >= deadline {
            let _ = op.Cancel();
            return Err("timeout".to_owned());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct WinRtManager(Manager);

impl SmtcManager for WinRtManager {
    fn sessions(&self) -> Result<Vec<Box<dyn SmtcSession>>, String> {
        let list = self.0.GetSessions().map_err(|e| e.to_string())?;
        let n = list.Size().map_err(|e| e.to_string())?;
        let mut out: Vec<Box<dyn SmtcSession>> = Vec::new();
        for i in 0..n {
            // 列挙の途中で消えたセッションは飛ばす。
            if let Ok(s) = list.GetAt(i) {
                out.push(Box::new(WinRtSession(s)));
            }
        }
        Ok(out)
    }
}

struct WinRtSession(Session);

impl SmtcSession for WinRtSession {
    fn aumid(&self) -> String {
        self.0
            .SourceAppUserModelId()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default()
    }

    fn timeline(&self) -> Result<Timeline, String> {
        let e = |e: windows::core::Error| e.to_string();
        let pb = self.0.GetPlaybackInfo().map_err(e)?;
        let tl = self.0.GetTimelineProperties().map_err(e)?;
        let ctrl = pb.Controls().map_err(e)?;
        // 速さは無いアプリがある(IReference が空)。読めなければ None(= 1倍)。
        let rate = pb.PlaybackRate().ok().and_then(|r| r.Value().ok());
        Ok(Timeline {
            status: pb.PlaybackStatus().map_err(e)?.0,
            rate,
            start: tl.StartTime().map_err(e)?.duration,
            end: tl.EndTime().map_err(e)?.duration,
            position: tl.Position().map_err(e)?.duration,
            updated: tl.LastUpdatedTime().map_err(e)?.universal_time,
            can_seek: ctrl.IsPlaybackPositionEnabled().unwrap_or(false),
            can_play: ctrl.IsPlayEnabled().unwrap_or(false),
            can_pause: ctrl.IsPauseEnabled().unwrap_or(false),
        })
    }

    fn props(&self) -> Result<(String, String), String> {
        let op = self
            .0
            .TryGetMediaPropertiesAsync()
            .map_err(|e| e.to_string())?;
        let props = wait(&op, PROPS_TIMEOUT)?;
        let title = props
            .Title()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let artist = props
            .Artist()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        Ok((title, artist))
    }

    fn play(&self, play: bool) -> Result<bool, String> {
        let op = if play {
            self.0.TryPlayAsync()
        } else {
            self.0.TryPauseAsync()
        }
        .map_err(|e| e.to_string())?;
        wait(&op, CALL_TIMEOUT)
    }

    fn seek(&self, ticks: i64) -> Result<bool, String> {
        let op = self
            .0
            .TryChangePlaybackPositionAsync(ticks)
            .map_err(|e| e.to_string())?;
        wait(&op, CALL_TIMEOUT)
    }
}
