//! レイアウトと描くものの一覧のテスト。Python 版 `test_settings.StylesheetTest` 3件の置き換えと、
//! `test_pin.test_button_at_bottom_toggles` の位置の分、`test_pane.test_unfilled_bar_matches_panel_background`。

use std::time::Instant;

use super::*;
use crate::audio_demo::DemoBackend;
use crate::audio_worker::Backend;
use crate::pane::{AudioPort, Mode};

struct Port(Vec<crate::audio::AppInfo>);

impl AudioPort for Port {
    fn apps(&self) -> &[crate::audio::AppInfo] {
        &self.0
    }
    fn request(&mut self, _op: crate::audio_worker::Op, _key: &str) -> u64 {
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

fn demo_pane() -> Pane {
    let mut port = Port(DemoBackend::new().capture().unwrap().apps);
    let mut pane = Pane::new();
    pane.set_remember_group_open(true); // 組を開いて、全部の行を見る(1e-1)
    pane.open(Mode::Key, &mut port, Instant::now());
    pane
}

const W: i32 = 320;
const H: i32 = 900;

fn center(r: &Rect) -> (i32, i32) {
    ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
}

fn covers(d: &Draw, x: i32, y: i32) -> Option<Rgb> {
    let inside = |r: &Rect| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
    match d {
        Draw::Fill { rect, color }
        | Draw::Round { rect, color, .. }
        | Draw::Ellipse { rect, color } => inside(rect).then_some(*color),
        _ => None,
    }
}

// test_settings.StylesheetTest.test_default_accent
#[test]
fn style_default_accent() {
    assert_eq!(palette(false, None).acc, 0x2f6fd6);
    assert_eq!(palette(true, None).acc, 0x6ea1ff);
}

// test_settings.StylesheetTest.test_bar_color_overrides_accent
#[test]
fn style_bar_color_overrides_accent() {
    assert_eq!(palette(false, Some("#ff8800")).acc, 0xff8800);
    assert_eq!(palette(true, Some("#ff8800")).acc, 0xff8800);
    assert_eq!(palette(false, Some("orange")).acc, LIGHT.acc); // 読めない色は使わない
    assert_eq!(palette(false, Some("#12345")).acc, LIGHT.acc);
}

// test_settings.StylesheetTest.test_unfilled_side_is_transparent と
// test_pane.test_unfilled_bar_matches_panel_background(11/18: 埋まっていない側がグレーの帯になっていた)
#[test]
fn style_unfilled_side_is_panel_background() {
    let pane = demo_pane();
    let l = layout(&pane, W, H, 96);
    let colors = LIGHT;
    let list = draw_list(&pane, &l, &colors);
    let game = l
        .rows
        .iter()
        .find(|r| pane.rows[r.index].key == "game")
        .unwrap(); // 30%: 右側は空いている
    let (_, cy) = center(&game.slider);
    let right = game.slider.right - 4;
    let left = game.slider.left + 2;
    // 上に重なって描かれる最後のものが、その点の色
    let top_color = |x, y| list.iter().rev().find_map(|d| covers(d, x, y));
    assert_eq!(top_color(right, cy), Some(colors.bg));
    assert_eq!(top_color(left, cy), Some(colors.acc));
}

// test_pin.test_button_at_bottom_toggles の位置の分
#[test]
fn pin_button_is_below_the_list() {
    let pane = demo_pane();
    let l = layout(&pane, W, H, 96);
    assert!(l.pin.top >= l.list.bottom);
    assert_eq!(l.pin.right, W - PAD); // 右下
    assert!(l.title.bottom <= l.list.top);
    let (x, y) = center(&l.pin);
    assert_eq!(hit_test(&l, x, y), Some(Hit::Pin));
}

#[test]
fn hit_test_uses_the_same_layout_as_drawing() {
    let pane = demo_pane();
    let l = layout(&pane, W, H, 120);
    let row = &l.rows[1];
    let (mx, my) = center(&row.mute);
    assert_eq!(hit_test(&l, mx, my), Some(Hit::Mute(1)));
    let (_, sy) = center(&row.slider);
    assert_eq!(hit_test(&l, row.slider.left, sy), Some(Hit::Slider(1, 0)));
    assert_eq!(
        hit_test(&l, row.slider.right, sy),
        Some(Hit::Slider(1, 100))
    );
    assert_eq!(
        hit_test(&l, (row.slider.left + row.slider.right) / 2, sy),
        Some(Hit::Slider(1, 50))
    );
    let (nx, ny) = center(&row.name);
    assert_eq!(hit_test(&l, nx, ny), Some(Hit::Row(1)));
    assert_eq!(hit_test(&l, 2, 2), None); // 一覧の外
    // つまみは、描いた位置で掴める
    let drawn = draw_list(&pane, &l, &LIGHT);
    let handle = drawn
        .iter()
        .filter_map(|d| match d {
            Draw::Ellipse { rect, .. }
                if rect.top >= row.rect.top && rect.bottom <= row.rect.bottom =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .next()
        .unwrap();
    let (hx, hy) = center(&handle);
    match hit_test(&l, hx, hy) {
        Some(Hit::Slider(1, v)) => assert!((v - pane.rows[1].volume).abs() <= 1, "{v}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn layout_scales_with_dpi() {
    let pane = demo_pane();
    let l = layout(&pane, 480, H, 144); // 150%
    let row = &l.rows[0];
    assert_eq!(row.rect.height(), 78); // 52 × 1.5
    assert_eq!(l.rows[1].rect.top - row.rect.top, 81); // (52 + 2) × 1.5
}

#[test]
fn rows_outside_the_list_are_not_laid_out() {
    let mut pane = demo_pane();
    // 2行ぶんしか見えない高さ
    let h = scale(PAD + TITLE_H + GAP, 96) + 2 * ROW_H + ROW_GAP + scale(GAP + FOOT_H + PAD, 96);
    pane.set_viewport(viewport_logical(h, 96));
    assert_eq!(pane.viewport_h, 2 * ROW_H + ROW_GAP);
    let l = layout(&pane, W, h, 96);
    assert_eq!(l.rows.len(), 2);
    pane.scroll_by(ROW_H + ROW_GAP);
    let l = layout(&pane, W, h, 96);
    assert_eq!(l.rows.first().map(|r| r.index), Some(1));
}

#[test]
fn gone_row_draws_badge_and_grey_bar() {
    let mut pane = demo_pane();
    let apps: Vec<_> = DemoBackend::new()
        .capture()
        .unwrap()
        .apps
        .into_iter()
        .filter(|a| a.key != "spotify")
        .collect();
    pane.apply_apps(&apps);
    let l = layout(&pane, W, H, 96);
    let drawn = draw_list(&pane, &l, &LIGHT);
    assert!(
        drawn
            .iter()
            .any(|d| matches!(d, Draw::Text { text, .. } if text == GONE_BADGE))
    );
    let spotify = l
        .rows
        .iter()
        .find(|r| pane.rows[r.index].key == "spotify")
        .unwrap();
    let (_, cy) = center(&spotify.slider);
    let color = drawn
        .iter()
        .rev()
        .find_map(|d| covers(d, spotify.slider.left + 2, cy));
    assert_eq!(color, Some(LIGHT.sub)); // 使えないつまみは灰色
}

#[test]
fn muted_row_shows_mute_glyph_and_pin_glyph_follows_state() {
    let mut pane = demo_pane();
    let l = layout(&pane, W, H, 96);
    let drawn = draw_list(&pane, &l, &LIGHT);
    let glyphs: Vec<String> = drawn
        .iter()
        .filter_map(|d| match d {
            Draw::Text {
                text,
                font: Font::Icon,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect();
    // zoom だけがミュート(デモ)。最後はピン。
    assert_eq!(
        glyphs
            .iter()
            .filter(|g| **g == GLYPH_MUTE.to_string())
            .count(),
        1
    );
    assert_eq!(glyphs.last().unwrap(), &GLYPH_PIN.to_string());
    pane.set_pinned(true);
    let drawn = draw_list(&pane, &layout(&pane, W, H, 96), &LIGHT);
    assert!(
        drawn
            .iter()
            .any(|d| matches!(d, Draw::Text { text, .. } if *text == GLYPH_PINNED.to_string()))
    );
}

#[test]
fn note_row_is_taller_and_draws_the_note() {
    let mut pane = demo_pane();
    let mut port = Port(DemoBackend::new().capture().unwrap().apps);
    let now = Instant::now();
    pane.toggle_mute(0, &mut port, now);
    pane.tick(now + crate::pane::PENDING_NOTE_DELAY, true, &mut port);
    let l = layout(&pane, W, H, 96);
    assert_eq!(l.rows[0].rect.height(), ROW_H + NOTE_H);
    assert_eq!(
        l.rows[1].rect.top - l.rows[0].rect.top,
        ROW_H + NOTE_H + ROW_GAP
    );
    let note = l.rows[0].note.unwrap();
    assert!(note.top >= l.rows[0].mute.bottom && note.bottom <= l.rows[0].rect.bottom);
    assert!(l.rows[1].note.is_none());
    let drawn = draw_list(&pane, &l, &LIGHT);
    assert!(drawn.iter().any(|d| matches!(d,
        Draw::Para { text, color, .. } if text == crate::pane::WAITING_NOTE && *color == LIGHT.warn)));
}

#[test]
fn status_line_pushes_the_list_down() {
    let mut pane = demo_pane();
    let before = layout(&pane, W, H, 96).list.top;
    pane.status = crate::pane::LOADING_NOTE.to_owned();
    let l = layout(&pane, W, H, 96);
    let status = l.status.unwrap();
    assert_eq!(status.height(), STATUS_H);
    assert_eq!(l.list.top, before + STATUS_H + GAP);
    assert!(status.bottom <= l.list.top);
    let drawn = draw_list(&pane, &l, &LIGHT);
    assert!(drawn.iter().any(|d| matches!(d,
        Draw::Para { text, .. } if text == crate::pane::LOADING_NOTE)));
}

// ---- Python 版 test_1b の、位置と色の分 ----

#[test]
fn row_wheel_test_wheel_over_slider_goes_to_row() {
    let pane = demo_pane();
    let l = layout(&pane, W, H, 96);
    let row = &l.rows[1];
    let (x, y) = center(&row.slider);
    assert_eq!(row_at(&l, x, y), Some(1));
    let (x, y) = center(&row.mute);
    assert_eq!(row_at(&l, x, y), Some(1));
    assert_eq!(row_at(&l, l.pin.left + 2, l.pin.top + 2), None);
}

#[test]
fn meter_test_bar_color_reaches_meter() {
    let mut pane = demo_pane();
    pane.rows[0].level = 1.0;
    let colors = palette(false, Some("#ff8800"));
    let l = layout(&pane, W, H, 96);
    let meter = l.rows[0].meter;
    let drawn = draw_list(&pane, &l, &colors);
    let (x, y) = (meter.right - 3, meter.bottom - 1); // 一番高い棒
    let color = drawn.iter().rev().find_map(|d| covers(d, x, y));
    assert_eq!(color, Some(0xff8800));
}

#[test]
fn meter_sits_right_of_badge_and_name() {
    let pane = demo_pane();
    let l = layout(&pane, W, H, 96);
    let row = &l.rows[0];
    assert_eq!(row.meter.right, row.rect.right - 8);
    assert!(row.badge.right < row.meter.left);
    assert!(row.name.right < row.badge.left);
}

#[test]
fn bar_color_hex_round_trips() {
    // トレイで選んだ色(Win32 の 0x00BBGGRR)→ 設定の #rrggbb → 描く色(0xRRGGBB)が同じ色になる。
    for rgb in [0xff8800, 0x2f6fd6, 0x000000, 0xffffff, 0x0a0b0c] {
        let picked = crate::gdi_paint::colorref(rgb);
        let hex = to_hex(crate::gdi_paint::rgb_from_colorref(picked));
        assert_eq!(hex.len(), 7);
        assert_eq!(parse_color(&hex), Some(rgb), "{hex}");
        assert_eq!(palette(true, Some(&hex)).acc, rgb);
    }
    assert_eq!(to_hex(0xff8800), "#ff8800"); // 小文字(Python 版の QColor.name() と同じ)
}

// ---- 変わった所だけ描き直す(段階3 F5: 開いている間の CPU)

#[test]
fn dirty_same_list_needs_nothing() {
    let pane = demo_pane();
    let colors = palette(false, None);
    let l = layout(&pane, W, H, 96);
    let a = draw_list(&pane, &l, &colors);
    let b = draw_list(&pane, &l, &colors);
    assert_eq!(dirty_rects(&a, &b), Some(Vec::new()));
}

#[test]
fn dirty_meter_change_stays_inside_the_meter() {
    let mut pane = demo_pane();
    let colors = palette(false, None);
    let l = layout(&pane, W, H, 96);
    let before = draw_list(&pane, &l, &colors);
    pane.rows[0].level = 1.0;
    let after = draw_list(&pane, &l, &colors);
    let dirty = dirty_rects(&before, &after).expect("small change");
    assert!(!dirty.is_empty());
    let meter = l.rows[0].meter;
    for r in &dirty {
        assert!(
            r.left >= meter.left - 1
                && r.right <= meter.right + 1
                && r.top >= meter.top - 1
                && r.bottom <= meter.bottom + 1,
            "{r:?} is outside {meter:?}"
        );
    }
    // 名前・音量の数字は描き直しに入らない(ここが重かった)。
    let name = after
        .iter()
        .find(|d| {
            matches!(d, Draw::Text { rect, text, .. } if rect.left == l.rows[0].name.left
                && *text == pane.rows[0].name)
        })
        .expect("name text");
    assert!(dirty.iter().all(|r| !touches(name, r)));
}

#[test]
fn dirty_whole_pane_when_the_list_changes_shape() {
    let mut pane = demo_pane();
    let colors = palette(false, None);
    let l = layout(&pane, W, H, 96);
    let before = draw_list(&pane, &l, &colors);
    pane.pinned = !pane.pinned; // ピンの下地が出る・消える(数が変わる)
    let after = draw_list(&pane, &l, &colors);
    assert_ne!(before.len(), after.len());
    assert_eq!(dirty_rects(&before, &after), None);
}

#[test]
fn dirty_whole_pane_when_too_much_changes() {
    let pane = demo_pane();
    let l = layout(&pane, W, H, 96);
    let light = draw_list(&pane, &l, &palette(false, None));
    let dark = draw_list(&pane, &l, &palette(true, None));
    assert_eq!(dirty_rects(&light, &dark), None);
}

#[test]
fn touches_keeps_clips_and_skips_far_items() {
    let far = Rect {
        left: 1000,
        top: 1000,
        right: 1010,
        bottom: 1010,
    };
    assert!(touches(&Draw::Clip(None), &far));
    let fill = Draw::Fill {
        rect: Rect {
            left: 0,
            top: 0,
            right: 10,
            bottom: 10,
        },
        color: 0,
    };
    assert!(!touches(&fill, &far));
    // 角丸のはみ出しの1ピクセルも入れる。
    let edge = Rect {
        left: 10,
        top: 0,
        right: 11,
        bottom: 1,
    };
    assert!(touches(&fill, &edge));
}
