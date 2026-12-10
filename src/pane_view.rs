//! ペインのレイアウトと「描くものの一覧」(段階1a-3)。Windows には触らない。
//!
//! 描画とクリックの判定は、どちらも同じ `Layout` から作る(Codex の指摘: ずれないように1か所で計算する)。
//! 寸法は論理ピクセル(拡大率 100% のとき)で決め、DPI で掛け直した物理ピクセルで返す。
//! 窓の側(`src/win/pane_window.rs`)は、`Draw` の一覧を GDI で描くだけ。

use crate::geometry::{Rect, scale};
use crate::pane::{Pane, PaneRow};

/// 余白(論理ピクセル)。
pub const PAD: i32 = 8;
pub const TITLE_H: i32 = 16;
pub const GAP: i32 = 6;
pub const FOOT_H: i32 = 26;
pub const ROW_H: i32 = 52;
pub const ROW_GAP: i32 = 2;
const ROW_PAD_X: i32 = 8;
const ROW_PAD_Y: i32 = 6;
const LINE_H: i32 = 20;
const ICON_W: i32 = 20;
const MUTE_W: i32 = 24;
const VALUE_W: i32 = 26;
const BADGE_W: i32 = 34;
const SPACING: i32 = 6;
const GROOVE_H: i32 = 4;
const HANDLE_D: i32 = 12;
const PIN_W: i32 = 28;
/// メーター(4本の棒)の大きさ。Python 版の Meter と同じ 22×14。
const METER_W: i32 = 22;
const METER_H: i32 = 14;
const METER_BAR_W: i32 = 3;
const METER_BAR_GAP: i32 = 2;
/// 行の下の知らせ(2行まで)の高さ。知らせのある行だけ、このぶん高くなる。
pub const NOTE_H: i32 = 32;
/// 上の段の文(2行まで)の高さ。
pub const STATUS_H: i32 = 30;
/// 「鳴っていない」組の見出しの行の高さ(段階1e-1)。
pub const GROUP_H: i32 = 28;
/// 再生バーの段(▶・位置・シークバー・長さ)の高さ。再生バーのある行だけ、このぶん高くなる(段階1d)。
pub const PLAY_H: i32 = 22;
const POS_W: i32 = 38;
const DUR_W: i32 = 44;
/// 再生・一時停止の記号(Segoe Fluent Icons)。
pub const GLYPH_PLAY: char = '\u{E768}';
pub const GLYPH_PAUSE: char = '\u{E769}';

/// 出力先の一覧の1行の高さ(段階2a。Python 版の DeviceRow は文字1行+上下 2px)。
pub const DEVICE_H: i32 = 24;
/// 出力先の一覧の字下げ(Python 版の DeviceRow の左の余白 26 と、アプリの行の 8 の差)。
pub const DEVICE_INDENT: i32 = 18;
/// いまの出力先の印。
pub const CURRENT_MARK: &str = "\u{25CF}";

/// 行の高さ(論理ピクセル)。
pub fn row_height(row: &PaneRow) -> i32 {
    if row.is_group {
        return GROUP_H;
    }
    if row.is_device() {
        return DEVICE_H;
    }
    let play = if row.play.is_some() { PLAY_H } else { 0 };
    let note = if row.note.is_some() { NOTE_H } else { 0 };
    ROW_H + play + note
}

/// 上の段の文が一覧から取る高さ(論理ピクセル。文が無ければ 0)。
pub fn status_height(status: &str) -> i32 {
    if status.is_empty() { 0 } else { STATUS_H + GAP }
}

/// Segoe Fluent Icons の記号(12/06 ユーザー決定: カラーの絵文字の代わりに Fluent アイコン)。
pub const GLYPH_VOLUME: char = '\u{E767}';
pub const GLYPH_MUTE: char = '\u{E74F}';
pub const GLYPH_PIN: char = '\u{E718}';
pub const GLYPH_PINNED: char = '\u{E840}';
pub const GLYPH_APP: char = '\u{E71D}';
pub const GLYPH_SYSTEM: char = '\u{E713}';
/// タブの行の頭の記号(ファビコンの代わり。ファビコンの画像は後の段階で)。
pub const GLYPH_TAB: char = '\u{E774}';
/// ソロのボタンの記号(Segoe Fluent Icons の Headphone。Python 版は 🎧)。
pub const GLYPH_SOLO: char = '\u{E7F6}';
/// ソロ中に黙っている行の濃さ(Python 版の SOLO_DIM_OPACITY。11/19 ユーザー指示: ソロ以外をグレーアウト)。
pub const SOLO_DIM_OPACITY: f32 = 0.4;

/// 色を背景へ寄せる(`opacity` が 1 ならそのまま、0 なら背景。Qt の QGraphicsOpacityEffect と同じ見え方)。
pub fn fade(color: Rgb, bg: Rgb, opacity: f32) -> Rgb {
    let ch = |c: Rgb, shift: u32| ((c >> shift) & 0xFF) as f32;
    let mix = |shift: u32| {
        let v = ch(bg, shift) + (ch(color, shift) - ch(bg, shift)) * opacity;
        (v.round().clamp(0.0, 255.0) as Rgb) << shift
    };
    mix(16) | mix(8) | mix(0)
}

/// 描くもの1つの色を、関数で変える(色の無い `Clip` はそのまま)。
fn set_color(d: &mut Draw, f: impl Fn(Rgb) -> Rgb) {
    match d {
        Draw::Fill { color, .. }
        | Draw::Round { color, .. }
        | Draw::Para { color, .. }
        | Draw::Frame { color, .. }
        | Draw::Ellipse { color, .. }
        | Draw::Text { color, .. } => *color = f(*color),
        Draw::Clip(_) => {}
    }
}

/// タブの行の字下げ(Python 版の TabRow の左の余白 26 と、アプリの行の 8 の差)。
pub const TAB_INDENT: i32 = 18;

pub const GONE_BADGE: &str = "終了";

/// 0xRRGGBB。
pub type Rgb = u32;

/// 色。Python 版の LIGHT / DARK と同じ値。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub bg: Rgb,
    pub fg: Rgb,
    pub sub: Rgb,
    pub sel: Rgb,
    pub line: Rgb,
    pub acc: Rgb,
    pub warn: Rgb,
}

pub const LIGHT: Palette = Palette {
    bg: 0xf3f3f3,
    fg: 0x1b1b1b,
    sub: 0x5f5f5f,
    sel: 0xdfe7f5,
    line: 0xd6d6d6,
    acc: 0x2f6fd6,
    warn: 0xb5470b,
};

pub const DARK: Palette = Palette {
    bg: 0x202020,
    fg: 0xf0f0f0,
    sub: 0xa8a8a8,
    sel: 0x2d3a52,
    line: 0x3a3a3a,
    acc: 0x6ea1ff,
    warn: 0xf0a060,
};

/// `#rrggbb` を読む。読めなければ None。
pub fn parse_color(s: &str) -> Option<Rgb> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// `#rrggbb` にする(設定に書く形。Python 版の QColor.name() と同じ小文字)。
pub fn to_hex(rgb: Rgb) -> String {
    format!("#{:06x}", rgb & 0xFF_FFFF)
}

/// ライトかダークかと、音量バーの色(設定。無ければ既定)から色を決める。
pub fn palette(dark: bool, bar_color: Option<&str>) -> Palette {
    let mut p = if dark { DARK } else { LIGHT };
    if let Some(acc) = bar_color.and_then(parse_color) {
        p.acc = acc;
    }
    p
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Font {
    /// 見出し・名前・値(11px)。
    Small,
    /// 「終了」の印(10px)。
    Badge,
    /// ボタンの記号(Segoe Fluent Icons、15px)。
    Icon,
    /// 行の頭のアプリの記号(Segoe Fluent Icons、16px)。
    AppIcon,
}

impl Font {
    /// 文字の高さ(論理ピクセル)。
    pub fn px(self) -> i32 {
        match self {
            Font::Small => 11,
            Font::Badge => 10,
            Font::Icon => 15,
            Font::AppIcon => 16,
        }
    }

    pub fn is_icon(self) -> bool {
        matches!(self, Font::Icon | Font::AppIcon)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// 描くもの1つ。座標は窓の中の物理ピクセル。
#[derive(Debug, Clone, PartialEq)]
pub enum Draw {
    Fill {
        rect: Rect,
        color: Rgb,
    },
    Round {
        rect: Rect,
        radius: i32,
        color: Rgb,
    },
    /// 折り返す文(知らせ)。入りきらなければ最後の行の末尾を「…」にする。
    Para {
        rect: Rect,
        text: String,
        color: Rgb,
        font: Font,
    },
    /// 枠だけの角丸(「終了」の印)。
    Frame {
        rect: Rect,
        radius: i32,
        color: Rgb,
    },
    Ellipse {
        rect: Rect,
        color: Rgb,
    },
    Text {
        rect: Rect,
        text: String,
        color: Rgb,
        font: Font,
        align: Align,
    },
    /// ここから先は、この範囲の外に描かない(None で外す)。
    Clip(Option<Rect>),
}

/// 1行の部品の位置。
#[derive(Debug, Clone, PartialEq)]
pub struct RowLayout {
    pub index: usize,
    pub rect: Rect,
    pub icon: Rect,
    pub name: Rect,
    pub badge: Rect,
    /// ピークメーター(見出しの右端)。
    pub meter: Rect,
    pub mute: Rect,
    /// ソロのボタン(アプリの行だけ。段階2b)。
    pub solo: Option<Rect>,
    /// スライダーの、つまみが動く範囲(左端 = 0%、右端 = 100%)。
    pub slider: Rect,
    pub value: Rect,
    /// 行の下の知らせ(あるときだけ)。
    pub note: Option<Rect>,
    /// タブの行(題名を押すとタブへ移動する)。
    pub is_tab: bool,
    /// 再生バーの段(あるときだけ)。
    pub play: Option<PlayLayout>,
    /// 「鳴っていない」組の見出しの行(押すと開閉)。
    pub is_group: bool,
    /// 全体の音量の行(名前か印を押すと、出力先の一覧を開閉)。
    pub is_master: bool,
    /// 出力先の一覧の行(押すとその機器へ切り替える)。
    pub is_device: bool,
}

/// 再生バーの段の部品の位置。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayLayout {
    pub button: Rect,
    pub pos: Rect,
    /// シークバーの、つまみが動く範囲(ライブ配信では None)。
    pub seek: Option<Rect>,
    pub dur: Rect,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub dpi: u32,
    pub panel: Rect,
    pub title: Rect,
    /// 上の段の文(あるときだけ)。
    pub status: Option<Rect>,
    pub list: Rect,
    pub pin: Rect,
    /// 一覧の中で見えている行だけ。
    pub rows: Vec<RowLayout>,
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
    Rect {
        left,
        top,
        right,
        bottom,
    }
}

fn intersects(a: &Rect, b: &Rect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn contains(r: &Rect, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// 印の幅(論理ピクセル)。2文字の「終了」は前と同じ 34、長い印(「状態未取得」)はそのぶん広げる。
fn badge_width(text: &str) -> i32 {
    (text.chars().count() as i32 * 10 + 14).max(BADGE_W)
}

/// 一覧の見えている高さ(論理ピクセル)。窓の高さ(物理)と DPI から。
pub fn viewport_logical(height: i32, dpi: u32) -> i32 {
    let s = |v| scale(v, dpi);
    let list_h = height - s(PAD) - s(TITLE_H) - s(GAP) - s(GAP) - s(FOOT_H) - s(PAD);
    // 物理 → 論理(切り捨て)
    (list_h.max(0) as i64 * crate::geometry::BASE_DPI as i64 / dpi as i64) as i32
}

/// 板(幅 `width`・高さ `height` の物理ピクセル)の中の位置を決める。
pub fn layout(pane: &Pane, width: i32, height: i32, dpi: u32) -> Layout {
    let s = |v| scale(v, dpi);
    let panel = rect(0, 0, width, height);
    let title = rect(s(PAD), s(PAD), width - s(PAD), s(PAD) + s(TITLE_H));
    let foot_top = height - s(PAD) - s(FOOT_H);
    let pin = rect(
        width - s(PAD) - s(PIN_W),
        foot_top,
        width - s(PAD),
        height - s(PAD),
    );
    let status = (!pane.status.is_empty()).then(|| {
        let top = title.bottom + s(GAP);
        rect(s(PAD), top, width - s(PAD), top + s(STATUS_H))
    });
    let list = rect(
        s(PAD),
        title.bottom + s(GAP) + s(status_height(&pane.status)),
        width - s(PAD),
        foot_top - s(GAP),
    );
    let mut rows = Vec::new();
    let mut y = 0; // 一覧の中の行の上端(論理ピクセル)
    for (index, row) in pane.rows.iter().enumerate() {
        if pane.is_hidden(index) {
            continue; // 畳んだタブの行は場所も取らない
        }
        let top = list.top + s(y - pane.scroll);
        let r = rect(list.left, top, list.right, top + s(row_height(row)));
        y += row_height(row) + ROW_GAP;
        if !intersects(&r, &list) {
            continue;
        }
        let head_top = r.top + s(ROW_PAD_Y);
        let ctl_top = head_top + s(LINE_H) + s(2);
        let indent = if row.is_tab() { s(TAB_INDENT) } else { 0 };
        let inner_left = r.left + s(ROW_PAD_X) + indent;
        let inner_right = r.right - s(ROW_PAD_X);
        let icon = rect(
            inner_left,
            head_top,
            inner_left + s(ICON_W),
            head_top + s(LINE_H),
        );
        // 見出しは左から: 記号・名前・「終了」の印・メーター(Python 版の head の並び)。
        let meter_top = head_top + (s(LINE_H) - s(METER_H)) / 2;
        let meter = rect(
            inner_right - s(METER_W),
            meter_top,
            inner_right,
            meter_top + s(METER_H),
        );
        let badge_w = row.badge().map_or(BADGE_W, badge_width);
        let badge = rect(
            meter.left - s(SPACING) - s(badge_w),
            head_top + s(3),
            meter.left - s(SPACING),
            head_top + s(LINE_H) - s(3),
        );
        let name = rect(
            icon.right + s(SPACING),
            head_top,
            badge.left - s(SPACING),
            head_top + s(LINE_H),
        );
        let mute = rect(
            inner_left,
            ctl_top,
            inner_left + s(MUTE_W),
            ctl_top + s(LINE_H),
        );
        let value = rect(
            inner_right - s(VALUE_W),
            ctl_top,
            inner_right,
            ctl_top + s(LINE_H),
        );
        // つまみの半径ぶん内側を「動く範囲」にする(0% と 100% でもつまみが行からはみ出さない)。
        let half = s(HANDLE_D) / 2;
        // ソロのボタンはミュートの右(アプリの行だけ。Python 版の ctl の並び: ミュート・ソロ・スライダー・値)。
        let solo = pane.solo_usable(index).then(|| {
            rect(
                mute.right + s(SPACING),
                ctl_top,
                mute.right + s(SPACING) + s(MUTE_W),
                ctl_top + s(LINE_H),
            )
        });
        let slider_left = solo.map_or(mute.right, |b| b.right);
        let slider = rect(
            slider_left + s(SPACING) + half,
            ctl_top,
            value.left - s(SPACING) - half,
            ctl_top + s(LINE_H),
        );
        // 再生バーの段は、操作の段の下。
        let play = row.play.as_ref().map(|p| {
            let top = r.top + s(ROW_H) - s(4);
            let line = |left, right| rect(left, top, right, top + s(LINE_H));
            let button = line(inner_left, inner_left + s(MUTE_W));
            let pos = line(
                button.right + s(SPACING),
                button.right + s(SPACING) + s(POS_W),
            );
            let live = p.pb.duration == crate::bridge::MediaLength::Live;
            // ライブ配信はシークバーの代わりに、右端へ「LIVE」(Python 版と同じ)。
            let dur = if live {
                line(pos.right + s(SPACING), inner_right)
            } else {
                line(inner_right - s(DUR_W), inner_right)
            };
            let seek =
                (!live).then(|| line(pos.right + s(SPACING) + half, dur.left - s(SPACING) - half));
            PlayLayout {
                button,
                pos,
                seek,
                dur,
            }
        });
        // 知らせは操作の段(と再生バーの段)の下。
        let note = row.note.is_some().then(|| {
            let extra = if row.play.is_some() { s(PLAY_H) } else { 0 };
            let note_top = r.top + s(ROW_H) - s(4) + extra;
            rect(
                inner_left,
                note_top,
                inner_right,
                note_top + s(NOTE_H) - s(ROW_PAD_Y) + s(4),
            )
        });
        rows.push(RowLayout {
            index,
            rect: r,
            icon,
            name,
            badge,
            meter,
            mute,
            solo,
            slider,
            value,
            note,
            is_tab: row.is_tab(),
            play,
            is_group: row.is_group,
            is_master: row.is_master(),
            is_device: row.is_device(),
        });
    }
    Layout {
        dpi,
        panel,
        title,
        status,
        list,
        pin,
        rows,
    }
}

/// スライダーの上の x の位置を、0〜100 の値にする。
pub fn slider_value(slider: &Rect, x: i32) -> i32 {
    let w = slider.width().max(1);
    let v = ((x - slider.left) as f32 / w as f32 * 100.0).round() as i32;
    v.clamp(0, 100)
}

/// つまみの中心の x。
fn handle_x(slider: &Rect, volume: i32) -> i32 {
    slider.left + (slider.width() as i64 * volume.clamp(0, 100) as i64 / 100) as i32
}

/// その点の下にある行(ミュート・スライダーの上も含む)。行の上のホイールが使う(Python 版は、スライダーの上の
/// ホイールも行が先に受け取っていた: `test_wheel_over_slider_goes_to_row`)。
pub fn row_at(layout: &Layout, x: i32, y: i32) -> Option<usize> {
    match hit_test(layout, x, y)? {
        Hit::Mute(i)
        | Hit::Slider(i, _)
        | Hit::Title(i)
        | Hit::Play(i)
        | Hit::Seek(i, _)
        | Hit::Devices(i)
        | Hit::Solo(i)
        | Hit::Row(i) => Some(i),
        Hit::Group(_) | Hit::Device(_) => None, // 見出し・出力先の一覧の上のホイールは何もしない
        Hit::Pin => None,
    }
}

/// 押した場所。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Mute(usize),
    /// スライダー(押した位置の値)。
    Slider(usize, i32),
    /// タブの行の題名(押すとタブへ移動)。
    Title(usize),
    /// 再生・一時停止のボタン。
    Play(usize),
    /// シークバー(押した位置。左端 0〜右端 1000)。
    Seek(usize, i32),
    /// 「鳴っていない」組の見出し(押すと開閉)。
    Group(usize),
    /// 全体の音量の行の名前か印(押すと出力先の一覧を開閉)。
    Devices(usize),
    /// ソロのボタン(段階2b)。
    Solo(usize),
    /// 出力先の一覧の行(押すとその機器へ切り替える。サウンド設定の行なら Windows の画面)。
    Device(usize),
    Row(usize),
    Pin,
}

pub fn hit_test(layout: &Layout, x: i32, y: i32) -> Option<Hit> {
    if contains(&layout.pin, x, y) {
        return Some(Hit::Pin);
    }
    if !contains(&layout.list, x, y) {
        return None;
    }
    let row = layout.rows.iter().find(|r| contains(&r.rect, x, y))?;
    if row.is_group {
        return Some(Hit::Group(row.index));
    }
    if row.is_device {
        return Some(Hit::Device(row.index));
    }
    if row.is_master && (contains(&row.name, x, y) || contains(&row.badge, x, y)) {
        return Some(Hit::Devices(row.index));
    }
    if contains(&row.mute, x, y) {
        return Some(Hit::Mute(row.index));
    }
    if row.solo.is_some_and(|b| contains(&b, x, y)) {
        return Some(Hit::Solo(row.index));
    }
    // つまみの半径ぶん、動く範囲の外側も掴める。
    let half = scale(HANDLE_D, layout.dpi) / 2;
    let grab = rect(
        row.slider.left - half,
        row.slider.top,
        row.slider.right + half,
        row.slider.bottom,
    );
    if contains(&grab, x, y) {
        return Some(Hit::Slider(row.index, slider_value(&row.slider, x)));
    }
    if row.is_tab && contains(&row.name, x, y) {
        return Some(Hit::Title(row.index));
    }
    if let Some(play) = &row.play {
        if contains(&play.button, x, y) {
            return Some(Hit::Play(row.index));
        }
        if let Some(seek) = &play.seek {
            let grab = rect(seek.left - half, seek.top, seek.right + half, seek.bottom);
            if contains(&grab, x, y) {
                return Some(Hit::Seek(row.index, seek_permille(seek, x)));
            }
        }
    }
    Some(Hit::Row(row.index))
}

/// シークバーの上の x を、左端 0〜右端 1000 にする。
pub fn seek_permille(seek: &Rect, x: i32) -> i32 {
    let w = seek.width().max(1);
    (((x - seek.left) as i64 * 1000) / w as i64).clamp(0, 1000) as i32
}

/// 点いている棒の数(消えた行は 0)。
fn lit_bars(row: &PaneRow) -> usize {
    if row.gone {
        0
    } else {
        crate::pane::lit(row.level)
    }
}

/// 再生バーの段: ▶/⏸・位置・シークバー(埋まった側とつまみ)・長さ(または LIVE・--:--)。
fn draw_play_line(
    out: &mut Vec<Draw>,
    pl: &PlayLayout,
    play: &crate::pane::playback::PlayRow,
    gone: bool,
    now: std::time::Instant,
    colors: &Palette,
    dpi: u32,
) {
    use crate::bridge::MediaLength;
    use crate::pane::playback::fmt_time;
    let s = |v| scale(v, dpi);
    let ink = if gone { colors.sub } else { colors.fg };
    out.push(Draw::Text {
        rect: pl.button,
        text: if play.playing() {
            GLYPH_PAUSE
        } else {
            GLYPH_PLAY
        }
        .to_string(),
        color: ink,
        font: Font::Icon,
        align: Align::Center,
    });
    let position = play.position(now);
    out.push(Draw::Text {
        rect: pl.pos,
        text: fmt_time(position),
        color: colors.sub,
        font: Font::Small,
        align: Align::Left,
    });
    let dur_text = match play.pb.duration {
        MediaLength::Live => "LIVE".to_owned(),
        MediaLength::Unknown => "--:--".to_owned(),
        MediaLength::Seconds(d) => fmt_time(d),
    };
    out.push(Draw::Text {
        rect: pl.dur,
        text: dur_text,
        color: colors.sub,
        font: Font::Small,
        align: Align::Right,
    });
    let Some(seek) = &pl.seek else {
        return;
    };
    // シークできないとき(長さが分からない・シーク不可・休止中)は灰色。
    let bar = if play.can_seek(gone) {
        colors.acc
    } else {
        colors.sub
    };
    let fraction = match play.pb.duration {
        MediaLength::Seconds(d) if d > 0.0 => (position / d).clamp(0.0, 1.0),
        _ => 0.0,
    };
    let cy = (seek.top + seek.bottom) / 2;
    let hx = seek.left + (seek.width() as f64 * fraction) as i32;
    let groove_top = cy - s(GROOVE_H) / 2;
    if hx > seek.left {
        out.push(Draw::Round {
            rect: rect(seek.left, groove_top, hx, groove_top + s(GROOVE_H)),
            radius: s(2),
            color: bar,
        });
    }
    let r = s(HANDLE_D) / 2;
    out.push(Draw::Ellipse {
        rect: rect(hx - r, cy - r, hx - r + s(HANDLE_D), cy - r + s(HANDLE_D)),
        color: bar,
    });
}

/// 描くものの一覧。
pub fn draw_list(pane: &Pane, layout: &Layout, colors: &Palette) -> Vec<Draw> {
    let s = |v| scale(v, layout.dpi);
    let mut out = vec![
        Draw::Fill {
            rect: layout.panel,
            color: colors.bg,
        },
        // 右の縁の線
        Draw::Fill {
            rect: rect(
                layout.panel.right - 1,
                0,
                layout.panel.right,
                layout.panel.bottom,
            ),
            color: colors.line,
        },
        Draw::Text {
            rect: layout.title,
            text: "Otosata".to_owned(),
            color: colors.sub,
            font: Font::Small,
            align: Align::Left,
        },
    ];
    // タイトルの右: 拡張との接続(通信が無いときは出さない)。
    if let Some(ext) = pane.ext_status() {
        out.push(Draw::Text {
            rect: layout.title,
            text: ext.to_owned(),
            color: colors.sub,
            font: Font::Small,
            align: Align::Right,
        });
    }
    if let Some(rect) = layout.status {
        out.push(Draw::Para {
            rect,
            text: pane.status.clone(),
            color: colors.warn,
            font: Font::Small,
        });
    }
    out.push(Draw::Clip(Some(layout.list)));
    for rl in &layout.rows {
        let row = &pane.rows[rl.index];
        if rl.index == pane.sel {
            out.push(Draw::Round {
                rect: rl.rect,
                radius: s(6),
                color: colors.sel,
            });
        }
        if row.is_group {
            // 「▸ 音声プロセス(無音/停止) (N)」(開いているときは ▾)。
            let arrow = if pane.group_open {
                '\u{25BE}'
            } else {
                '\u{25B8}'
            };
            out.push(Draw::Text {
                rect: rect(
                    rl.rect.left + s(ROW_PAD_X),
                    rl.rect.top,
                    rl.rect.right - s(ROW_PAD_X),
                    rl.rect.bottom,
                ),
                text: format!("{arrow} {}", row.name),
                color: colors.sub,
                font: Font::Small,
                align: Align::Left,
            });
            continue;
        }
        if let Some(current) = row.device {
            // 出力先の一覧の1行: 「● 名前」(いまの出力先)/「　名前」。
            let mark = if current { CURRENT_MARK } else { "\u{3000}" };
            out.push(Draw::Text {
                rect: rect(
                    rl.rect.left + s(ROW_PAD_X) + s(DEVICE_INDENT),
                    rl.rect.top,
                    rl.rect.right - s(ROW_PAD_X),
                    rl.rect.bottom,
                ),
                text: format!("{mark} {}", row.name),
                color: colors.fg,
                font: Font::Small,
                align: Align::Left,
            });
            continue;
        }
        let row_start = out.len(); // ここから先がこの行の絵(薄くするときに使う)
        let ink = if row.gone { colors.sub } else { colors.fg };
        out.push(Draw::Text {
            rect: rl.icon,
            text: if row.is_master() {
                GLYPH_VOLUME
            } else if row.is_tab() {
                GLYPH_TAB
            } else if row.is_system {
                GLYPH_SYSTEM
            } else {
                GLYPH_APP
            }
            .to_string(),
            color: colors.sub,
            font: Font::AppIcon,
            align: Align::Center,
        });
        // 名前は小さく、薄い色(Python 版の ElidedLabel と同じ)。入りきらなければ末尾を「…」にする(窓の側)。
        let name_right = match row.badge() {
            Some(_) => rl.name.right,
            None if row.is_tab() => rl.meter.right, // タブの行はメーターも出さない
            None => rl.badge.right,
        };
        out.push(Draw::Text {
            rect: rect(rl.name.left, rl.name.top, name_right, rl.name.bottom),
            text: row.name.clone(),
            color: colors.sub,
            font: Font::Small,
            align: Align::Left,
        });
        if let Some(badge) = row.badge() {
            // 灰色のつまみだけでは「音量0になった」に見えた(11/21 PC-A)。消えたことを文字で出す。
            // タブは「状態未取得」「休止中」「凍結中」「保護」も同じ形で出す。
            out.push(Draw::Frame {
                rect: rl.badge,
                radius: s(3),
                color: colors.line,
            });
            out.push(Draw::Text {
                rect: rl.badge,
                text: badge.to_owned(),
                color: colors.sub,
                font: Font::Badge,
                align: Align::Center,
            });
        }
        // メーター: 4本の棒を下そろえで、低い順に点ける(点いていない棒は線の色)。
        let on = lit_bars(row);
        // タブごとの鳴っている量は Windows から取れないので、タブの行はメーターを出さない。
        let meter_bars = if row.is_tab() {
            0
        } else {
            crate::pane::METER_THRESHOLDS.len() as i32
        };
        for i in 0..meter_bars {
            let left = rl.meter.left + s(2 + i * (METER_BAR_W + METER_BAR_GAP));
            let bar_h = s(4 + i * 3);
            out.push(Draw::Fill {
                rect: rect(
                    left,
                    rl.meter.bottom - bar_h,
                    left + s(METER_BAR_W),
                    rl.meter.bottom,
                ),
                color: if (i as usize) < on {
                    colors.acc
                } else {
                    colors.line
                },
            });
        }
        if row.is_tab() && row.gone {
            // 消えたタブ: 最後のミュートを今の値として見せない(Python 版の「?」)。
            out.push(Draw::Text {
                rect: rl.mute,
                text: "?".to_owned(),
                color: colors.sub,
                font: Font::Small,
                align: Align::Center,
            });
        } else {
            out.push(Draw::Text {
                rect: rl.mute,
                text: if row.muted { GLYPH_MUTE } else { GLYPH_VOLUME }.to_string(),
                color: ink,
                font: Font::Icon,
                align: Align::Center,
            });
        }
        if let Some(b) = rl.solo {
            // ソロのボタン。ソロ中の行は押した形(選んだ行と同じ色の下地)。
            if pane.is_solo(rl.index) {
                out.push(Draw::Round {
                    rect: b,
                    radius: s(4),
                    color: colors.sel,
                });
            }
            out.push(Draw::Text {
                rect: b,
                text: GLYPH_SOLO.to_string(),
                color: ink,
                font: Font::Icon,
                align: Align::Center,
            });
        }
        // スライダー: 埋まった側だけを塗る。埋まっていない側は塗らない(ペインの背景のまま。11/18 ユーザー指示)。
        // 動かせないつまみ(消えた行・操作できる動画が無いタブ・休止中のタブ)は灰色。
        let bar = if row.volume_usable() {
            colors.acc
        } else {
            colors.sub
        };
        let cy = (rl.slider.top + rl.slider.bottom) / 2;
        let hx = handle_x(&rl.slider, row.volume);
        let groove_top = cy - s(GROOVE_H) / 2;
        if hx > rl.slider.left {
            out.push(Draw::Round {
                rect: rect(rl.slider.left, groove_top, hx, groove_top + s(GROOVE_H)),
                radius: s(2),
                color: bar,
            });
        }
        let r = s(HANDLE_D) / 2;
        out.push(Draw::Ellipse {
            rect: rect(hx - r, cy - r, hx - r + s(HANDLE_D), cy - r + s(HANDLE_D)),
            color: bar,
        });
        out.push(Draw::Text {
            rect: rl.value,
            text: row.volume.to_string(),
            color: ink,
            font: Font::Small,
            align: Align::Right,
        });
        if let (Some(pl), Some(play)) = (&rl.play, &row.play) {
            draw_play_line(
                &mut out,
                pl,
                play,
                row.gone,
                pane.clock(),
                colors,
                layout.dpi,
            );
        }
        if let (Some(rect), Some(note)) = (rl.note, &row.note) {
            out.push(Draw::Para {
                rect,
                text: note.text.clone(),
                color: colors.warn,
                font: Font::Small,
            });
        }
        if row.dimmed {
            // ソロ中に黙っている行: 記号・文字・つまみごと薄くする(見た目だけ。操作はできるまま)。
            for d in &mut out[row_start..] {
                set_color(d, |c| fade(c, colors.bg, SOLO_DIM_OPACITY));
            }
        }
    }
    out.push(Draw::Clip(None));
    if pane.pinned {
        out.push(Draw::Round {
            rect: layout.pin,
            radius: s(4),
            color: colors.sel,
        });
    }
    out.push(Draw::Text {
        rect: layout.pin,
        text: if pane.pinned { GLYPH_PINNED } else { GLYPH_PIN }.to_string(),
        color: colors.fg,
        font: Font::Icon,
        align: Align::Center,
    });
    out
}

/// 描き直しの四角を一度にいくつまで覚えるか。これより多く変わったら、全部を描き直す。
const MAX_DIRTY: usize = 32;

impl Draw {
    /// 描くと色が変わるかもしれない範囲。`Clip` は描かないので None。
    /// 角丸・円は GDI が右と下へ1ピクセルはみ出して描くので、四方に1ピクセル広げておく。
    pub fn area(&self) -> Option<Rect> {
        let r = match self {
            Draw::Fill { rect, .. }
            | Draw::Round { rect, .. }
            | Draw::Para { rect, .. }
            | Draw::Frame { rect, .. }
            | Draw::Ellipse { rect, .. }
            | Draw::Text { rect, .. } => *rect,
            Draw::Clip(_) => return None,
        };
        Some(rect(r.left - 1, r.top - 1, r.right + 1, r.bottom + 1))
    }
}

/// 前に描いた一覧 `old` を `new` に変えるとき、描き直しが要る四角(Python 版で Qt が部品ごとに
/// `update()` していたのと同じ考え: 変わった所だけ描く)。何も変わらなければ空。
/// 並びが変わった(数が違う・切り抜きが変わった)・変わった所が多すぎるときは None(全部を描き直す)。
pub fn dirty_rects(old: &[Draw], new: &[Draw]) -> Option<Vec<Rect>> {
    if old.len() != new.len() {
        return None;
    }
    let mut out = Vec::new();
    for (a, b) in old.iter().zip(new) {
        if a == b {
            continue;
        }
        // 消える前の場所と、新しい場所の両方を描き直す。
        let (old_area, new_area) = (a.area()?, b.area()?);
        out.push(old_area);
        if new_area != old_area {
            out.push(new_area);
        }
        if out.len() > MAX_DIRTY {
            return None;
        }
    }
    Some(out)
}

/// `d` を描くと `dirty` の中に色が乗るか。切り抜きの出入りは、いつも通す(対になっているので)。
pub fn touches(d: &Draw, dirty: &Rect) -> bool {
    d.area().is_none_or(|a| intersects(&a, dirty))
}

#[cfg(test)]
mod tests;
