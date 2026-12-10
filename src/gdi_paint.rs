//! 「描くものの一覧」(`pane_view::Draw`)を GDI で描く(段階1a-3)。Win32 の境界。
//!
//! 常駐のペインの窓(`src/win/pane_window.rs`)と、画面に出さずに画像へ描く確かめ
//! (`examples/render_pane.rs`)の両方から使う。

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreatePen, CreateSolidBrush,
    DEFAULT_CHARSET, DT_CENTER, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, DeleteObject, DrawTextW, Ellipse, FF_DONTCARE,
    FW_NORMAL, FillRect, GetStockObject, HDC, HFONT, IntersectClipRect, NULL_BRUSH, NULL_PEN,
    OUT_DEFAULT_PRECIS, PS_SOLID, RestoreDC, RoundRect, SaveDC, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::core::w;

use crate::geometry::{Rect, scale};
use crate::pane_view::{Align, Draw, Font};

/// DPI ごとに作って持ち回すフォント。DPI が変わったら作り直す(描くたびには作らない)。
pub struct Fonts {
    pub dpi: u32,
    small: HFONT,
    badge: HFONT,
    icon: HFONT,
    app_icon: HFONT,
}

impl Fonts {
    pub fn new(dpi: u32) -> Self {
        let make = |font: Font| {
            let face = if font.is_icon() {
                w!("Segoe Fluent Icons")
            } else {
                w!("Yu Gothic UI")
            };
            unsafe {
                CreateFontW(
                    -scale(font.px(), dpi),
                    0,
                    0,
                    0,
                    FW_NORMAL.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    FF_DONTCARE.0 as u32,
                    face,
                )
            }
        };
        Fonts {
            dpi,
            small: make(Font::Small),
            badge: make(Font::Badge),
            icon: make(Font::Icon),
            app_icon: make(Font::AppIcon),
        }
    }

    pub fn get(&self, font: Font) -> HFONT {
        match font {
            Font::Small => self.small,
            Font::Badge => self.badge,
            Font::Icon => self.icon,
            Font::AppIcon => self.app_icon,
        }
    }
}

impl Drop for Fonts {
    /// フォントは GDI の資源。持ち主(この値)が捨てられるときに返す。
    fn drop(&mut self) {
        for f in [self.small, self.badge, self.icon, self.app_icon] {
            unsafe {
                let _ = DeleteObject(f.into());
            }
        }
    }
}

/// 一覧を順に描く。`hdc` はふつう、裏の画面(メモリ DC)。
///
/// # Safety
/// `hdc` は有効な DC で、`fonts` はその間生きていること。
pub unsafe fn paint_list(hdc: HDC, list: &[Draw], fonts: &Fonts) {
    unsafe {
        SetBkMode(hdc, TRANSPARENT);
        for d in list {
            draw_one(hdc, d, fonts);
        }
    }
}

pub fn colorref(rgb: u32) -> COLORREF {
    // 0xRRGGBB → Win32 の 0x00BBGGRR
    let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
    COLORREF(r | (g << 8) | (b << 16))
}

/// Win32 の 0x00BBGGRR → 0xRRGGBB(`colorref` の逆)。
pub fn rgb_from_colorref(c: COLORREF) -> u32 {
    let c = c.0;
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

fn to_rect(r: &Rect) -> RECT {
    RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// 1つ描く。ブラシ・ペンは描くたびに作って、その場で返す(数が少ないので持ち回さない)。
unsafe fn draw_one(hdc: HDC, d: &Draw, fonts: &Fonts) {
    unsafe {
        match d {
            Draw::Fill { rect, color } => {
                let brush = CreateSolidBrush(colorref(*color));
                FillRect(hdc, &to_rect(rect), brush);
                let _ = DeleteObject(brush.into());
            }
            Draw::Round {
                rect,
                radius,
                color,
            } => shape(hdc, *color, |hdc| {
                let _ = RoundRect(
                    hdc,
                    rect.left,
                    rect.top,
                    rect.right + 1,
                    rect.bottom + 1,
                    radius * 2,
                    radius * 2,
                );
            }),
            Draw::Frame {
                rect,
                radius,
                color,
            } => {
                let pen = CreatePen(PS_SOLID, 1, colorref(*color));
                let old_pen = SelectObject(hdc, pen.into());
                let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
                let _ = RoundRect(
                    hdc,
                    rect.left,
                    rect.top,
                    rect.right,
                    rect.bottom,
                    radius * 2,
                    radius * 2,
                );
                SelectObject(hdc, old_brush);
                SelectObject(hdc, old_pen);
                let _ = DeleteObject(pen.into());
            }
            Draw::Ellipse { rect, color } => shape(hdc, *color, |hdc| {
                let _ = Ellipse(hdc, rect.left, rect.top, rect.right + 1, rect.bottom + 1);
            }),
            Draw::Text {
                rect,
                text,
                color,
                font,
                align,
            } => {
                let f = fonts.get(*font);
                let old = SelectObject(hdc, f.into());
                SetTextColor(hdc, colorref(*color));
                let mut rc = to_rect(rect);
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                let align = match align {
                    Align::Left => DT_LEFT,
                    Align::Center => DT_CENTER,
                    Align::Right => DT_RIGHT,
                };
                // 入りきらない名前は末尾を「…」にする。
                DrawTextW(
                    hdc,
                    &mut wide,
                    &mut rc,
                    align | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(hdc, old);
            }
            Draw::Para {
                rect,
                text,
                color,
                font,
            } => {
                let old = SelectObject(hdc, fonts.get(*font).into());
                SetTextColor(hdc, colorref(*color));
                let mut rc = to_rect(rect);
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                // 折り返して、入りきらない最後の行は末尾を「…」にする(DT_EDITCONTROL: 途中で切れた行を描かない)。
                DrawTextW(
                    hdc,
                    &mut wide,
                    &mut rc,
                    DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(hdc, old);
            }
            Draw::Clip(Some(rect)) => {
                SaveDC(hdc);
                IntersectClipRect(hdc, rect.left, rect.top, rect.right, rect.bottom);
            }
            Draw::Clip(None) => {
                let _ = RestoreDC(hdc, -1);
            }
        }
    }
}

/// 塗りつぶしの図形(枠線なし)。
unsafe fn shape(hdc: HDC, color: u32, f: impl FnOnce(HDC)) {
    unsafe {
        let brush = CreateSolidBrush(colorref(color));
        let old_brush = SelectObject(hdc, brush.into());
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        f(hdc);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        let _ = DeleteObject(brush.into());
    }
}
