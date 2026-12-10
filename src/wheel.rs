//! タスクバーの上のホイールでペインを開くかの判断(SPEC §2)。Python 版 `app/otosata/hook.py` の `should_open` の移植。
//!
//! フックそのもの(Win32)はここに置かない。ここは「どの窓の上で・どちら向きに・いつ回ったか」から
//! 開くかを決めるだけなので、Windows なしでテストできる。

use std::time::{Duration, Instant};

/// 1枚目のタスクバーと、2枚目以降のタスクバーの窓のクラス名。
pub const TASKBAR_CLASSES: [&str; 2] = ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

/// 1回のホイール操作で数回〜十数回イベントが来る(Python 版の試作2で実測)ので、最初の1回だけ開き、
/// 続きはこの間だけ無視する。
pub const DEBOUNCE: Duration = Duration::from_millis(300);

pub fn is_taskbar(class: &str) -> bool {
    TASKBAR_CLASSES.contains(&class)
}

/// タスクバーの上で、トレイの外で、上向きで、前回から DEBOUNCE 経っていれば開く。
/// `last` が None なら、まだ一度も回っていない。
pub fn should_open(
    root_class: &str,
    in_tray: bool,
    delta: i16,
    now: Instant,
    last: Option<Instant>,
) -> bool {
    is_taskbar(root_class)
        && !in_tray
        && delta > 0
        && last.is_none_or(|t| now.duration_since(t) >= DEBOUNCE)
}

/// 前回の時刻を覚えて、ホイールのイベントごとに「開くか」を答える。
#[derive(Debug, Default)]
pub struct WheelGate {
    last: Option<Instant>,
}

impl WheelGate {
    pub fn on_wheel(&mut self, root_class: &str, in_tray: bool, delta: i16, now: Instant) -> bool {
        let open = should_open(root_class, in_tray, delta, now, self.last);
        if is_taskbar(root_class) && delta > 0 {
            // 開かなかった続きのイベントでも待ち時間を延ばす(回し続けて何度も開かないように)。
            self.last = Some(now);
        }
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 基準の時刻 t0 から secs 秒後。Python 版のテストの「10.0 秒」などをそのまま書けるように。
    fn at(t0: Instant, secs: f64) -> Instant {
        t0 + Duration::from_secs_f64(secs)
    }

    // ---- Python 版 ShouldOpenTest の移植

    #[test]
    fn taskbars() {
        let now = Instant::now();
        assert!(should_open("Shell_TrayWnd", false, 120, now, None));
        assert!(should_open("Shell_SecondaryTrayWnd", false, 120, now, None));
    }

    #[test]
    fn not_taskbar() {
        let now = Instant::now();
        for class in ["", "Chrome_WidgetWin_1", "Progman", "shell_traywnd"] {
            assert!(!should_open(class, false, 120, now, None), "{class}");
        }
    }

    #[test]
    fn tray_is_excluded() {
        assert!(!should_open(
            "Shell_TrayWnd",
            true,
            120,
            Instant::now(),
            None
        ));
    }

    #[test]
    fn only_up() {
        let now = Instant::now();
        assert!(!should_open("Shell_TrayWnd", false, -120, now, None));
        assert!(!should_open("Shell_TrayWnd", false, 0, now, None));
        assert!(should_open("Shell_TrayWnd", false, 1, now, None)); // 細かく回るホイール
    }

    #[test]
    fn debounce() {
        let t0 = Instant::now();
        let last = Some(at(t0, 10.0));
        assert!(!should_open(
            "Shell_TrayWnd",
            false,
            120,
            at(t0, 10.29),
            last
        ));
        assert!(should_open("Shell_TrayWnd", false, 120, at(t0, 10.3), last));
    }

    // ---- WheelGate(Python 版では TaskbarWheelHook._hook_proc の中にあった分)

    #[test]
    fn gate_opens_once_per_burst() {
        let t0 = Instant::now();
        let mut gate = WheelGate::default();
        assert!(gate.on_wheel("Shell_TrayWnd", false, 120, at(t0, 0.0)));
        assert!(!gate.on_wheel("Shell_TrayWnd", false, 120, at(t0, 0.1)));
        assert!(!gate.on_wheel("Shell_TrayWnd", false, 120, at(t0, 0.2)));
    }

    #[test]
    fn gate_continuing_burst_extends_the_wait() {
        let t0 = Instant::now();
        let mut gate = WheelGate::default();
        assert!(gate.on_wheel("Shell_TrayWnd", false, 120, at(t0, 0.0)));
        // 0.2 秒おきに回し続けると、最初から 0.3 秒を過ぎても開かない。
        assert!(!gate.on_wheel("Shell_TrayWnd", false, 120, at(t0, 0.2)));
        assert!(!gate.on_wheel("Shell_TrayWnd", false, 120, at(t0, 0.4)));
        // 止めてから 0.3 秒経てば、また開く。
        assert!(gate.on_wheel("Shell_TrayWnd", false, 120, at(t0, 0.7)));
    }

    #[test]
    fn gate_tray_wheel_also_extends_the_wait() {
        let t0 = Instant::now();
        let mut gate = WheelGate::default();
        assert!(!gate.on_wheel("Shell_TrayWnd", true, 120, at(t0, 0.0)));
        assert!(!gate.on_wheel("Shell_TrayWnd", false, 120, at(t0, 0.1)));
    }

    #[test]
    fn gate_ignores_other_windows_and_down() {
        let t0 = Instant::now();
        let mut gate = WheelGate::default();
        assert!(!gate.on_wheel("Chrome_WidgetWin_1", false, 120, at(t0, 0.0)));
        assert!(!gate.on_wheel("Shell_TrayWnd", false, -120, at(t0, 0.1)));
        // ほかの窓や下向きは待ち時間に数えない。
        assert!(gate.on_wheel("Shell_TrayWnd", false, 120, at(t0, 0.2)));
    }
}
