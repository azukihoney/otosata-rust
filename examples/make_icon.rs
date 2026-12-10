//! exe とトレイのアイコン(`assets/otosata.ico`)を作る(段階1a-4)。
//!
//! Segoe Fluent Icons のスピーカー(`E767`。ペインのミュートのボタンと同じ記号)を、大きさごとに GDI で描いて、
//! 1つの .ico にまとめる。白い字を黒地に灰色のなめらかさ(ANTIALIASED_QUALITY)で描き、明るさを
//! 「不透明さ」として使う。色はアクセントの青で塗る。
//!
//! 作り直すとき: `cargo run --example make_icon`(できた .ico はリポジトリに入れる。ビルドのたびには作らない)。

use std::path::PathBuf;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FF_DONTCARE,
    FW_NORMAL, GdiFlush, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::core::w;

/// 入れる大きさ。16〜48 は小さいアイコン・タスクバー・エクスプローラーの一覧、256 は大きいアイコン。
const SIZES: [i32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
/// 塗る色(0xRRGGBB)。ライトのタスクバーでもダークのタスクバーでも見える青。
const COLOR: u32 = 0x3a7be0;
const GLYPH: &str = "\u{E767}";

fn main() {
    let images: Vec<(i32, Vec<u8>)> = SIZES.iter().map(|&s| (s, render(s))).collect();
    let ico = encode_ico(&images);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("otosata.ico");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &ico).unwrap();
    println!("wrote {} ({} bytes)", path.display(), ico.len());
}

/// 1つの大きさを描いて、上から下の順の BGRA(不透明さ付き)で返す。
fn render(size: i32) -> Vec<u8> {
    unsafe {
        let hdc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // 負 = 上から下の順
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .expect("CreateDIBSection");
        let old_bmp = SelectObject(hdc, bmp.into());
        // 字の箱いっぱいに描く(Fluent の記号は、箱の中に少し余白を持っている)。
        let font = CreateFontW(
            -size,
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
            ANTIALIASED_QUALITY,
            FF_DONTCARE.0 as u32,
            w!("Segoe Fluent Icons"),
        );
        let old_font = SelectObject(hdc, font.into());
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: size,
            bottom: size,
        };
        let mut text: Vec<u16> = GLYPH.encode_utf16().collect();
        DrawTextW(
            hdc,
            &mut text,
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = GdiFlush();
        let n = (size * size) as usize;
        let src = std::slice::from_raw_parts(bits as *const u8, n * 4);
        let (r, g, b) = (
            ((COLOR >> 16) & 0xFF) as u8,
            ((COLOR >> 8) & 0xFF) as u8,
            (COLOR & 0xFF) as u8,
        );
        let mut out = Vec::with_capacity(n * 4);
        for px in src.as_chunks::<4>().0 {
            let alpha = px[2]; // 白で描いたので、どの色の値も明るさ = 不透明さ
            out.extend_from_slice(&[b, g, r, alpha]);
        }
        SelectObject(hdc, old_font);
        SelectObject(hdc, old_bmp);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(hdc);
        out
    }
}

/// .ico の形にまとめる: 頭(6 バイト)・目次(1つ 16 バイト)・絵(BITMAPINFOHEADER + 下から上の BGRA + AND の面)。
fn encode_ico(images: &[(i32, Vec<u8>)]) -> Vec<u8> {
    let mut bodies: Vec<Vec<u8>> = Vec::new();
    for (size, bgra) in images {
        let s = *size as usize;
        let mut body = Vec::new();
        let header = [
            40u32.to_le_bytes().as_slice(),  // biSize
            &(s as i32).to_le_bytes(),       // biWidth
            &((s * 2) as i32).to_le_bytes(), // biHeight(色の面と AND の面の2つぶん)
            &1u16.to_le_bytes(),             // biPlanes
            &32u16.to_le_bytes(),            // biBitCount
            &0u32.to_le_bytes(),             // biCompression = BI_RGB
            &0u32.to_le_bytes(),             // biSizeImage
            &0i32.to_le_bytes(),             // biXPelsPerMeter
            &0i32.to_le_bytes(),             // biYPelsPerMeter
            &0u32.to_le_bytes(),             // biClrUsed
            &0u32.to_le_bytes(),             // biClrImportant
        ]
        .concat();
        body.extend_from_slice(&header);
        for row in (0..s).rev() {
            body.extend_from_slice(&bgra[row * s * 4..(row + 1) * s * 4]);
        }
        // AND の面は全部 0(透けるかどうかは不透明さで決まる)。1行は 4 バイトの倍数にそろえる。
        let mask_row = s.div_ceil(32) * 4;
        body.extend(std::iter::repeat_n(0u8, mask_row * s));
        bodies.push(body);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // 予約
    out.extend_from_slice(&1u16.to_le_bytes()); // 1 = アイコン
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for ((size, _), body) in images.iter().zip(&bodies) {
        let dim = if *size >= 256 { 0 } else { *size as u8 }; // 256 は 0 と書く決まり
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bit count
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += body.len();
    }
    for body in bodies {
        out.extend_from_slice(&body);
    }
    out
}
