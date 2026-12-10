//! 段階0.5 の試作4(読むだけ): SMTC(Windows のメディア操作)のセッション一覧と再生位置。
//!
//! 再生・一時停止・シークはしない(書き込みは手順を決めてから別に試す)。
//! 実行: `cargo run --example probe_smtc`

use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
};
use windows::core::Result;

/// WinRT の時間は 100ns 単位(1秒 = 10,000,000)。
const TICKS_PER_SECOND: f64 = 10_000_000.0;

fn main() -> Result<()> {
    // RequestAsync は「あとで結果が届く」約束(IAsyncOperation)を返す。join() でその場で待つ。
    // Otosata 本体では GUI を止めないよう、別スレッドで期限つきで待つ(段階1e)。
    let manager = Manager::RequestAsync()?.join()?;
    let sessions = manager.GetSessions()?;
    println!("SMTC のセッション: {} 件", sessions.Size()?);
    for i in 0..sessions.Size()? {
        print_session(&sessions.GetAt(i)?)?;
    }
    Ok(())
}

fn print_session(session: &Session) -> Result<()> {
    let app = session.SourceAppUserModelId()?.to_string_lossy();
    let status = session.GetPlaybackInfo()?.PlaybackStatus()?;
    let timeline = session.GetTimelineProperties()?;
    let position = timeline.Position()?.duration as f64 / TICKS_PER_SECOND;
    let end = timeline.EndTime()?.duration as f64 / TICKS_PER_SECOND;
    // 題名は取れないこともある(アプリが出していない)。取れなくても一覧は続ける。
    let title = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
        .and_then(|props| props.Title())
        .map(|t| t.to_string_lossy())
        .unwrap_or_default();
    // status の値: 4 = 再生中、5 = 一時停止(Python 版の試作3で実測)
    println!(
        "- {app}  status={}  {position:.1}s / {end:.1}s  「{title}」",
        status.0
    );
    Ok(())
}
