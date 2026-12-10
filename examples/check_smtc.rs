//! 段階1e-2 の確かめ(読むだけ): `smtc.rs` の SmtcEngine を本物の WinRT の窓口で1回動かし、読めた一覧を出す。
//! 再生・一時停止・シークはしない(書き込みは 1e-3 の手確認で)。
//! 実行: `cargo run --example check_smtc`

use otosata::smtc::{SmtcEngine, now_ticks};
use otosata::smtc_winrt;

fn main() {
    let mut engine = SmtcEngine::new(smtc_winrt::factory());
    match engine.read_all(now_ticks()) {
        Ok(media) => {
            println!("SMTC: {} 件", media.len());
            for m in media {
                println!(
                    "- {}  playing={}  {:.1}s / {:?}  seek={} play={} pause={}  「{}」 {}",
                    m.aumid,
                    m.playing,
                    m.position,
                    m.duration,
                    m.seekable,
                    m.can_play,
                    m.can_pause,
                    m.title,
                    m.artist
                );
            }
        }
        Err(e) => println!("読めなかった: {e}"),
    }
}
