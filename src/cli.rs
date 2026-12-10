//! 起動のしかた(引数)と、すでに常駐しているときの扱い。Python 版 `app.py` の `main` と `send_to_running`。
//!
//! Python 版: 引数なしで起動して常駐がいれば「開閉(マウスで呼んだときの形)」を頼んで終わる。
//! いなければ常駐を始める。`--toggle` / `--quit` は常駐がいなければ終了コード 1。
//!
//! Rust 版は二重起動を名前付きミューテックスで判定し、常駐の見えない制御用の窓へ命令番号を送る
//! (`docs/RUST-PORT-PLAN.md` 段階1a-1)。ここには Windows に触らない判断だけを置く。

/// 起動時の頼みごと。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// 引数なし: 常駐を始める(常駐がいれば開閉を頼む)。
    Run,
    /// `--toggle`: 常駐しているペインを開く/閉じる。
    Toggle,
    /// `--quit`: 常駐を終わらせる。
    Quit,
}

/// 読んだ引数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Args {
    pub request: Request,
    /// `--demo`: 本物の音量に触れない架空のアプリで動かす(Python 版と同じ)。常駐を始めるときだけ効く。
    pub demo: bool,
}

/// 引数(exe の名前を除く)を読む。Python 版の argparse と同じく、`--quit` は `--toggle` より強い。
pub fn parse_args<I, S>(args: I) -> Result<Args, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let (mut toggle, mut quit, mut demo) = (false, false, false);
    for arg in args {
        match arg.as_ref() {
            "--toggle" => toggle = true,
            "--quit" => quit = true,
            "--demo" => demo = true,
            other => return Err(format!("知らない引数です: {other}")),
        }
    }
    let request = if quit {
        Request::Quit
    } else if toggle {
        Request::Toggle
    } else {
        Request::Run
    };
    Ok(Args { request, demo })
}

/// 常駐の制御用の窓へ送る命令。窓メッセージの wParam に番号を載せる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteCommand {
    /// 開閉(マウスで呼んだときの形。SPEC §2 の「コマンド(.lnk)から」)。
    ToggleMouse,
    /// 常駐を終わらせる。
    Quit,
}

/// 受け取った常駐が返す合図。0 は「届いたが Otosata ではない窓」や失敗と区別できないので使わない。
pub const ACK: usize = 0x4F54_4F53; // "OTOS"

impl RemoteCommand {
    pub fn code(self) -> usize {
        match self {
            RemoteCommand::ToggleMouse => 1,
            RemoteCommand::Quit => 2,
        }
    }

    pub fn from_code(code: usize) -> Option<Self> {
        match code {
            1 => Some(RemoteCommand::ToggleMouse),
            2 => Some(RemoteCommand::Quit),
            _ => None,
        }
    }
}

/// 頼みごとを、常駐へ送る命令にする。引数なしと `--toggle` は、どちらも開閉を頼む(Python 版と同じ)。
pub fn remote_command(request: Request) -> RemoteCommand {
    match request {
        Request::Run | Request::Toggle => RemoteCommand::ToggleMouse,
        Request::Quit => RemoteCommand::Quit,
    }
}

/// 常駐を探して命令を送った結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    /// ミューテックスを自分が最初に作った = 常駐はいない。
    NotRunning,
    /// 常駐が受け取ったと返した。
    Delivered,
    /// ミューテックスはあるのに、期限までに制御用の窓が現れなかった(起動か終了の途中)。
    NoWindow,
    /// 窓はあるが、期限までに返事が無かった。送り直さない(`toggle` が2回効くと元に戻るため)。
    Timeout,
    /// 窓はあるが、送れなかった(Win32 のエラー番号)。管理者として動く常駐へは UIPI で拒まれる(5)。
    Refused(u32),
    /// 届いたが、決めた合図が返らなかった。
    NoAck,
}

pub const EXIT_OK: u8 = 0;
/// 常駐がいない(Python 版と同じ 1)。
pub const EXIT_NOT_RUNNING: u8 = 1;
/// 引数がおかしい。
pub const EXIT_BAD_ARGS: u8 = 2;
/// 常駐はいるようだが、命令が届いたか確かめられない。
pub const EXIT_UNREACHABLE: u8 = 3;
/// 常駐を始めようとしたが、始められなかった(ホットキーが取れない など)。
pub const EXIT_START_FAILED: u8 = 4;
/// 常駐の途中で、メッセージループがエラーになった。
pub const EXIT_LOOP_FAILED: u8 = 5;

/// 起動してからどうするか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// 自分が常駐になる。
    Resident,
    /// この終了コードで終わる。
    Exit(u8),
}

/// 頼みごとと、常駐を探した結果から、どうするかを決める。
///
/// 常駐がいるらしいのに届かなかったときは、2つ目の常駐を始めない(ホットキー・待ち受け口が重なるため)。
pub fn outcome(request: Request, lookup: Lookup) -> Outcome {
    match (request, lookup) {
        (Request::Run, Lookup::NotRunning) => Outcome::Resident,
        (Request::Toggle | Request::Quit, Lookup::NotRunning) => Outcome::Exit(EXIT_NOT_RUNNING),
        (_, Lookup::Delivered) => Outcome::Exit(EXIT_OK),
        (_, Lookup::NoWindow | Lookup::Timeout | Lookup::Refused(_) | Lookup::NoAck) => {
            Outcome::Exit(EXIT_UNREACHABLE)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: [&str; 0] = [];

    #[test]
    fn parse_no_args_is_run() {
        assert_eq!(parse_args(NONE).map(|a| a.request), Ok(Request::Run));
    }

    #[test]
    fn parse_toggle_and_quit() {
        assert_eq!(
            parse_args(["--toggle"]).map(|a| a.request),
            Ok(Request::Toggle)
        );
        assert_eq!(parse_args(["--quit"]).map(|a| a.request), Ok(Request::Quit));
    }

    #[test]
    fn parse_quit_wins_over_toggle() {
        // Python 版の main は --quit を先に見る。
        assert_eq!(
            parse_args(["--toggle", "--quit"]).map(|a| a.request),
            Ok(Request::Quit)
        );
        assert_eq!(
            parse_args(["--quit", "--toggle"]).map(|a| a.request),
            Ok(Request::Quit)
        );
    }

    #[test]
    fn parse_demo_flag() {
        assert_eq!(
            parse_args(["--demo"]),
            Ok(Args {
                request: Request::Run,
                demo: true
            })
        );
        assert!(!parse_args(NONE).unwrap().demo);
    }

    #[test]
    fn parse_unknown_is_error() {
        assert!(parse_args(["--debug"]).is_err());
        assert!(parse_args(["toggle"]).is_err());
    }

    #[test]
    fn run_and_toggle_both_ask_mouse_toggle() {
        // Python 版: 引数なしでも --toggle でも、常駐には "toggle"(toggle_mouse)を送る。
        assert_eq!(remote_command(Request::Run), RemoteCommand::ToggleMouse);
        assert_eq!(remote_command(Request::Toggle), RemoteCommand::ToggleMouse);
        assert_eq!(remote_command(Request::Quit), RemoteCommand::Quit);
    }

    #[test]
    fn command_code_roundtrip_and_unknown() {
        for cmd in [RemoteCommand::ToggleMouse, RemoteCommand::Quit] {
            assert_eq!(RemoteCommand::from_code(cmd.code()), Some(cmd));
        }
        assert_eq!(RemoteCommand::from_code(0), None);
        assert_eq!(RemoteCommand::from_code(3), None);
        assert_ne!(ACK, 0);
    }

    #[test]
    fn not_running_starts_resident_only_for_run() {
        assert_eq!(outcome(Request::Run, Lookup::NotRunning), Outcome::Resident);
        // Python 版 main: `--toggle` / `--quit` は常駐がいなければ 1。
        assert_eq!(
            outcome(Request::Toggle, Lookup::NotRunning),
            Outcome::Exit(EXIT_NOT_RUNNING)
        );
        assert_eq!(
            outcome(Request::Quit, Lookup::NotRunning),
            Outcome::Exit(EXIT_NOT_RUNNING)
        );
    }

    #[test]
    fn delivered_exits_zero_for_every_request() {
        for req in [Request::Run, Request::Toggle, Request::Quit] {
            assert_eq!(outcome(req, Lookup::Delivered), Outcome::Exit(EXIT_OK));
        }
    }

    #[test]
    fn unreachable_never_starts_a_second_resident() {
        let lookups = [
            Lookup::NoWindow,
            Lookup::Timeout,
            Lookup::Refused(5),
            Lookup::NoAck,
        ];
        for req in [Request::Run, Request::Toggle, Request::Quit] {
            for lookup in lookups {
                assert_eq!(
                    outcome(req, lookup),
                    Outcome::Exit(EXIT_UNREACHABLE),
                    "{req:?} {lookup:?}"
                );
            }
        }
    }
}
