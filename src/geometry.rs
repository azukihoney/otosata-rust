//! ペインの位置と大きさ(SPEC §2)。Python 版 `pane.py` の `open_pane` の配置の部分。
//!
//! Win32 の座標は物理ピクセル。Python 版は Qt の論理座標との変換を1か所にまとめていた(SPEC §2)。
//! Rust 版は最初から物理ピクセルだけで扱い、論理の大きさ(幅 320)はモニタの DPI で掛け直す。

/// ペインの幅(論理ピクセル。拡大率 100% のときの物理ピクセル)。
pub const PANEL_W: i32 = 320;

/// 拡大率 100% の DPI。
pub const BASE_DPI: u32 = 96;

/// Win32 の RECT と同じ形(右と下は含まない)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

/// 論理ピクセルを、その DPI の物理ピクセルにする(Win32 の MulDiv と同じく、ちょうど半分は 0 から遠い側へ丸める)。
/// 負の数(滑り出しの移動量など)も、正の数と左右対称に丸める。
pub fn scale(logical: i32, dpi: u32) -> i32 {
    let n = logical as i64 * dpi as i64;
    let base = BASE_DPI as i64;
    // Rust の整数の割り算は 0 の側へ切り捨てるので、符号と同じ向きに半分を足してから割る。
    let half = if n < 0 { -base / 2 } else { base / 2 };
    ((n + half) / base) as i32
}

/// 作業領域(タスクバーを除いた範囲)の左端に、上から下までの高さで置く。
/// 作業領域が狭ければ、幅をそこに収める。
pub fn pane_rect(work: Rect, dpi: u32) -> Rect {
    let width = scale(PANEL_W, dpi).min(work.width()).max(0);
    Rect {
        left: work.left,
        top: work.top,
        right: work.left + width,
        bottom: work.bottom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect {
        left: 0,
        top: 0,
        right: 3440,
        bottom: 1392,
    };

    #[test]
    fn scale_by_dpi() {
        assert_eq!(scale(320, 96), 320); // 100%
        assert_eq!(scale(320, 120), 400); // 125%
        assert_eq!(scale(320, 144), 480); // 150%
        assert_eq!(scale(320, 192), 640); // 200%
        assert_eq!(scale(15, 120), 19); // 18.75 → 19(四捨五入)
    }

    #[test]
    fn scale_negative_is_symmetric() {
        // MulDiv(-320, 144, 96) = -480。直す前は -479 になっていた(Codex の指摘、12/05)。
        assert_eq!(scale(-320, 144), -480);
        assert_eq!(scale(-15, 120), -19); // -18.75 → -19
        assert_eq!(scale(-2, 120), -3); // -2.5 → -3(0 から遠い側。MulDiv と同じ)
        assert_eq!(scale(2, 120), 3); // 2.5 → 3
        for v in [1, 7, 15, 320] {
            for dpi in [96, 120, 144, 168, 192] {
                assert_eq!(scale(-v, dpi), -scale(v, dpi), "{v} @ {dpi}");
            }
        }
    }

    #[test]
    fn pane_at_left_edge_full_height() {
        let r = pane_rect(WORK, 96);
        assert_eq!(
            r,
            Rect {
                left: 0,
                top: 0,
                right: 320,
                bottom: 1392
            }
        );
    }

    #[test]
    fn pane_on_monitor_left_of_primary() {
        // 2枚目のモニタがメインの左にあると、座標は負になる(SPEC §2)。
        let work = Rect {
            left: -1920,
            top: 120,
            right: 0,
            bottom: 1160,
        };
        let r = pane_rect(work, 144);
        assert_eq!(
            r,
            Rect {
                left: -1920,
                top: 120,
                right: -1440,
                bottom: 1160
            }
        );
    }

    #[test]
    fn pane_fits_narrow_work_area() {
        let work = Rect {
            left: 100,
            top: 0,
            right: 400,
            bottom: 800,
        };
        assert_eq!(pane_rect(work, 144).width(), 300);
    }
}
