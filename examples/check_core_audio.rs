//! 段階1a-2 の確かめ(読むだけ): 本物の Core Audio を、音声ワーカー(`AudioService`)経由で読む。
//!
//! 何も書き換えない。試作①(`cargo run --example probe_audio`)の出力と並べて、同じ値かを見る。
//! 2回読んで、同じセッションの token が変わらないこと、最後に後始末が成功することも確かめる。
//! 実行: `cargo run --example check_core_audio`

use std::time::{Duration, Instant};

use otosata::audio::sort_apps;
use otosata::audio_worker::{
    AudioEvent, AudioService, Backend, COMMAND_TIMEOUT, Factory, PollKind,
};
use otosata::core_audio::CoreAudioBackend;

fn main() {
    let factory: Factory = Box::new(|| {
        // ワーカーのスレッドの中で作る(COM の初期化もこのスレッド)。
        CoreAudioBackend::new().map(|b| Box::new(b) as Box<dyn Backend>)
    });
    let mut s = AudioService::new(factory, COMMAND_TIMEOUT, || {});
    s.start().expect("start worker");
    wait(&mut s, |s| s.is_ready() && !s.devices().is_empty());
    if s.is_unavailable() || !s.is_ready() {
        println!("読めなかった: {}", s.error());
        return;
    }

    let first = s.frame().clone();
    println!("== 出力先(有効なもの)");
    for d in s.devices() {
        let mark = if d.is_default { "*" } else { " " };
        println!("{mark} {}  [{}]", d.name, d.id);
    }
    if let Some(m) = &first.master {
        println!(
            "\n== 全体: {}  volume={:.2} muted={}",
            m.device_name, m.volume, m.muted
        );
    }
    println!(
        "\n== アプリの行(並べ替え後)  complete={}  sessions={}",
        first.complete,
        first.sessions.len()
    );
    let mut apps = first.apps.clone();
    sort_apps(&mut apps);
    for a in &apps {
        println!(
            "  {:<28} vol={:.2} muted={:<5} active={:<5} sessions={} key={}",
            a.name, a.volume, a.muted, a.active, a.session_count, a.key
        );
    }

    s.poll(PollKind::Peaks);
    let peaks_ready = s.frame_request();
    wait(&mut s, |s| {
        !s.peaks().0.is_empty() || s.frame_request() != peaks_ready
    });
    let (peaks, master) = s.peaks();
    println!("\n== ピーク  全体={master:.3}");
    for (key, level) in peaks {
        println!("  {level:.3}  {key}");
    }

    // 2回目の取得: 同じセッションは同じ token のまま(InstanceIdentifier から作っているため)。
    let before = s.frame_request();
    s.poll(PollKind::State);
    wait(&mut s, |s| s.frame_request() != before);
    let second = s.frame();
    let same: Vec<_> = first
        .sessions
        .iter()
        .filter(|a| second.sessions.iter().any(|b| b.token == a.token))
        .collect();
    println!(
        "\n== 2回目の取得: {} 件中 {} 件が同じ token(残りは2回の間に消えた・現れたセッション)",
        first.sessions.len(),
        same.len()
    );
    for v in &first.sessions {
        println!("  {}  {}", v.token.replace('\0', " | "), v.key);
    }

    s.shutdown();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut finished = None;
    while finished.is_none() && Instant::now() < deadline {
        for e in s.pump() {
            if let AudioEvent::ShutdownFinished(ok) = e {
                finished = Some(ok);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("\n== 後始末: {finished:?}(Some(true) なら COM を終えた)");
}

fn wait(s: &mut AudioService, cond: impl Fn(&AudioService) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        s.pump();
        if cond(s) || s.is_unavailable() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
