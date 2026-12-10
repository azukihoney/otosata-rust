//! 段階1a-3 の確かめ: ペインを画面に出さずに、画像(BMP)へ描く。常駐と同じ「描くものの一覧」と GDI の描き方を使う。
//!
//! 実行: `cargo run --example render_pane -- <出力フォルダ>`
//! 3枚描く: ライト 100%・ダーク 100%(消えた行・ミュート・📍固定)・ライト 150%(行が入りきらずスクロール)。

use std::path::Path;
use std::time::Instant;

use otosata::audio::AppInfo;
use otosata::audio_demo::DemoBackend;
use otosata::audio_worker::{Backend, Op};
use otosata::bridge::{MediaLength, TabInfo, Target};
use otosata::gdi_paint::{Fonts, paint_list};
use otosata::geometry::scale;
use otosata::pane::{AudioPort, Key, Mode, Pane};
use otosata::pane_view::{DARK, LIGHT, Palette, draw_list, layout, viewport_logical};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

struct Port(Vec<AppInfo>);

impl AudioPort for Port {
    fn apps(&self) -> &[AppInfo] {
        &self.0
    }
    fn request(&mut self, _op: Op, _key: &str) -> u64 {
        0
    }
    fn poll_state(&mut self) {}

    fn ready(&self) -> bool {
        true
    }

    fn error(&self) -> &str {
        ""
    }

    fn has_output(&self) -> bool {
        true
    }
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| ".".to_owned());
    let out = Path::new(&out);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let apps = DemoBackend::new().capture().unwrap().apps;

    // 1. ライト 100%: 開いた直後(一番上の行を選んでいる)
    let pane = open(&apps, 96, 420);
    render(&pane, LIGHT, 96, 420, &out.join("pane-light-100.bmp"));

    // 2. ダーク 100%: Spotify が消えた・Helium をミュート・Zoom を選ぶ・📍固定
    let mut pane = open(&apps, 96, 420);
    let mut port = Port(apps.clone());
    pane.key(Key::M, false, &mut port, Instant::now());
    let without: Vec<_> = apps
        .iter()
        .filter(|a| a.key != "spotify")
        .cloned()
        .map(|mut a| {
            if a.key == "helium" {
                a.muted = true;
            }
            a
        })
        .collect();
    pane.apply_apps(&without);
    pane.select(2);
    pane.set_pinned(true);
    render(&pane, DARK, 96, 420, &out.join("pane-dark-100.bmp"));

    // 3. ライト 150%: 高さが足りず、下の行が切れる(スクロールできる)
    let pane = open(&apps, 144, 420);
    render(&pane, LIGHT, 144, 420, &out.join("pane-light-150.bmp"));

    // 4. ライト 100%(1a-4・1b): 上の段にエラー、Spotify の行に「変更を確認中です」(行が高くなる)、メーター
    let mut pane = open(&apps, 96, 420);
    let mut port = Port(apps.clone());
    let now = Instant::now();
    pane.toggle_mute(1, &mut port, now);
    pane.tick(now + std::time::Duration::from_millis(250), true, &mut port);
    pane.status = otosata::audio_worker::ERR_LATE.to_owned();
    // 1b: メーター(Helium は 4本、Spotify は 2本)
    pane.rows[0].level = 0.6;
    pane.rows[1].level = 0.13;
    render(&pane, LIGHT, 96, 420, &out.join("pane-light-notes.bmp"));

    // 5. ライト 100%(1c-2): Helium の下にタブ。ふつう・ミュート・休止中・保護・状態未取得(消えた)。拡張: 接続中
    let mut port = Port(apps.clone());
    let mut pane = Pane::new();
    pane.set_tabs_enabled(true);
    pane.set_connected(true);
    let now = Instant::now();
    let tab = |id: i64, title: &str, index: i64| TabInfo {
        id,
        window_id: 1,
        index,
        title: title.to_owned(),
        favicon: String::new(),
        audible: true,
        muted: false,
        discarded: false,
        frozen: false,
        target: Some(Target {
            frame_id: 0,
            gen_id: format!("g{id}"),
            eid: 1,
            volume: 0.6,
            muted: false,
            paused: false,
            current_time: 95.0,
            duration: MediaLength::Seconds(754.0),
            seekable: true,
            advancing: None,
        }),
        kept: false,
        diag: None,
    };
    let mut muted = tab(2, "音楽のプレイリスト - YouTube", 1);
    muted.muted = true;
    // 1d: ミュートのタブは一時停止中・ライブ配信
    if let Some(t) = muted.target.as_mut() {
        t.paused = true;
        t.duration = MediaLength::Live;
        t.seekable = false;
    }
    let mut sleeping = tab(3, "休んでいるタブ", 2);
    sleeping.discarded = true;
    let mut kept = tab(4, "保護しているタブ", 3);
    kept.kept = true;
    let gone = tab(5, "閉じたタブ", 4);
    pane.set_tabs(
        vec![
            tab(
                1,
                "とても長い題名の動画のタブ - 説明が続いて入りきらない",
                0,
            ),
            muted,
            sleeping,
            kept,
            gone,
        ],
        now,
    );
    pane.open(Mode::Key, &mut port, now);
    pane.tick(now + std::time::Duration::from_millis(300), true, &mut port);
    pane.set_viewport(viewport_logical(720, 96));
    let without_gone: Vec<TabInfo> = pane
        .rows
        .iter()
        .filter_map(|r| r.tab.as_ref().map(|t| t.info.clone()))
        .filter(|t| t.id != 5)
        .collect();
    pane.set_tabs(without_gone, now);
    pane.select(1);
    render(&pane, LIGHT, 96, 720, &out.join("pane-light-tabs.bmp"));

    // 6. ライト・ダーク 100%(2a): 一番上に全体の音量の行、出力先の一覧を開いて2つ目を選ぶ
    let mut backend = DemoBackend::new();
    let frame = backend.capture().unwrap();
    let mut port = MasterPort {
        apps: frame.apps,
        master: frame.master,
        solo: None,
        devices: backend.read_devices().unwrap(),
    };
    for (colors, name) in [
        (LIGHT, "pane-light-master.bmp"),
        (DARK, "pane-dark-master.bmp"),
    ] {
        let mut pane = Pane::new();
        let now = Instant::now();
        pane.open(Mode::Key, &mut port, now);
        pane.tick(now + std::time::Duration::from_millis(300), true, &mut port);
        pane.set_viewport(viewport_logical(520, 96));
        pane.toggle_devices();
        pane.select(2);
        render(&pane, colors, 96, 520, &out.join(name));
    }

    // 7. ダーク 100%(2b): Spotify がソロ。ほかの黙っている行は薄く、ソロのボタンは押した形
    for a in &mut port.apps {
        a.muted = a.key != "spotify";
    }
    port.solo = Some("spotify".to_owned());
    let mut pane = Pane::new();
    let now = Instant::now();
    pane.open(Mode::Key, &mut port, now);
    pane.tick(now + std::time::Duration::from_millis(300), true, &mut port);
    pane.set_viewport(viewport_logical(520, 96));
    render(&pane, DARK, 96, 520, &out.join("pane-dark-solo.bmp"));
    render(&pane, LIGHT, 96, 520, &out.join("pane-light-solo.bmp"));
}

/// 全体の音量と出力機器のある窓口(段階2a の絵)。
struct MasterPort {
    apps: Vec<AppInfo>,
    solo: Option<String>,
    master: Option<otosata::audio::Master>,
    devices: Vec<otosata::audio::Device>,
}

impl AudioPort for MasterPort {
    fn apps(&self) -> &[AppInfo] {
        &self.apps
    }
    fn request(&mut self, _op: Op, _key: &str) -> u64 {
        0
    }
    fn poll_state(&mut self) {}
    fn ready(&self) -> bool {
        true
    }
    fn error(&self) -> &str {
        ""
    }
    fn has_output(&self) -> bool {
        true
    }
    fn master(&self) -> Option<&otosata::audio::Master> {
        self.master.as_ref()
    }
    fn devices(&self) -> &[otosata::audio::Device] {
        &self.devices
    }
    fn solo_key(&self) -> Option<&str> {
        self.solo.as_deref()
    }
}

fn open(apps: &[AppInfo], dpi: u32, h: i32) -> Pane {
    let mut port = Port(apps.to_vec());
    let mut pane = Pane::new();
    let now = Instant::now();
    pane.open(Mode::Key, &mut port, now);
    pane.tick(now + std::time::Duration::from_millis(300), true, &mut port);
    pane.set_viewport(viewport_logical(h, dpi));
    pane
}

fn render(pane: &Pane, colors: Palette, dpi: u32, h: i32, path: &Path) {
    let w = scale(otosata::geometry::PANEL_W, dpi);
    let l = layout(pane, w, h, dpi);
    let list = draw_list(pane, &l, &colors);
    let fonts = Fonts::new(dpi);
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        paint_list(mem, &list, &fonts);
        SelectObject(mem, old);
        // 上から下の順(高さを負にする)で、1画素 4 バイト(B, G, R, 0)として取り出す。
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        write_bmp(path, w, h, &pixels);
    }
    println!("{} ({w}x{h}, DPI {dpi})", path.display());
}

/// 32 ビットの BMP を書く(上から下の順)。
fn write_bmp(path: &Path, w: i32, h: i32, pixels: &[u8]) {
    let header = 14 + 40;
    let size = header + pixels.len();
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(header as u32).to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&(-h).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]);
    out.extend_from_slice(pixels);
    std::fs::write(path, out).expect("write bmp");
}
