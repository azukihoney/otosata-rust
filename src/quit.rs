//! 常駐の終わり方(段階2f)。Python 版 `app.py` の `Controller.quit`・`_audio_shutdown_finished`・
//! `_audio_shutdown_warning`・`_tab_solo_restore_failed`・`_finish_quit` の判断。Windows に触らない。
//!
//! 決まり:
//! - ソロのまま終わると、ほかのアプリがミュートのまま残る。終わる前にワーカーがソロを解き、確かめてから終わる。
//! - タブの例外の途中なら、先にタブのミュートを戻す(拡張が未接続なら、つながるまで常駐を続けて待つ)。
//! - 戻せなかった・確かめられなかったら、常駐を続けて知らせる(もう一度「終了」で頼み直せる)。
//! - 戻せないかもしれないアプリがあれば(再起動したアプリの引継ぎが止まった など)、知らせを出して
//!   5秒だけトレイを残してから終わる。その間は、入口(ホットキー・ホイール・トレイ・2回目の起動)を受け付けない。
//!
//! 常駐(`src/win/resident.rs`)は、ここが返す `QuitAction` を順に Win32 で行う。

use std::time::Duration;

use crate::pane::tab_solo::TabSoloPhase;

/// 警告を読めるように、トレイを残しておく長さ(Python 版の SHUTDOWN_WARNING_MS)。
pub const SHUTDOWN_WARNING: Duration = Duration::from_millis(5000);

pub const NOTE_TAB_OFFLINE: &str = "拡張が未接続のためタブのミュート復元を確認できません。常駐を続け、再接続後に復元してから終了します";
pub const NOTE_AUDIO_FAILED: &str =
    "音声の復元を確認できないため常駐を続けています。状態を確認してから、もう一度終了してください";
pub const NOTE_AUDIO_PENDING: &str =
    "音声の復元を確認中のため常駐を続けています。結果が返るまで操作を再送せずに待っています";
pub const NOTE_TAB_FAILED: &str =
    "タブのミュート復元を確認できないため常駐を続けています。もう一度終了してください";

/// 常駐にやってもらうこと。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuitAction {
    /// タブの例外を止めて(タブのミュートを戻して)から、ワーカーの後始末へ進む(ペインの `Next::Quit`)。
    StopTabSoloThenShutdown,
    /// ワーカーに後始末を頼む(ソロを解いてから、COM を閉じる)。
    ShutdownAudio,
    /// トレイから知らせる。
    Notify(String),
    /// ログに残す(警告)。
    LogWarning(String),
    /// 入口を閉じる: ペインを隠して止め、トレイのメニュー・拡張との通信・SMTC・ホイールのフック・ホットキー・
    /// 2回目の起動の受け口を止める。
    CloseInputs,
    /// トレイを消して、すぐ終わる。
    CompleteNow,
    /// この時間だけトレイを残してから終わる。
    CompleteAfter(Duration),
}

#[derive(Debug, Default)]
pub struct QuitFlow {
    quitting: bool,
    /// 終わり始めた(入口を閉じた)。もう戻らない。
    finishing: bool,
    /// ワーカーから届いた、終わるときの警告。
    warning: String,
}

impl QuitFlow {
    pub fn new() -> Self {
        Self::default()
    }

    /// 終了を頼まれている(後始末の結果を待っている)。
    pub fn is_quitting(&self) -> bool {
        self.quitting
    }

    /// 入口を受け付けてよいか(終わり始めたら、ホットキー・トレイ・2回目の起動などを全部捨てる)。
    pub fn accepting_input(&self) -> bool {
        !self.finishing
    }

    /// 「終了」(トレイ・`--quit`)。`phase` はタブの例外の段階、`ext_ready` は拡張と版までそろっているか。
    pub fn quit(&mut self, phase: TabSoloPhase, ext_ready: bool) -> Vec<QuitAction> {
        if self.quitting || self.finishing {
            return Vec::new(); // 2回目は何もしない(後始末を二重に頼まない)
        }
        self.quitting = true;
        if phase == TabSoloPhase::Idle {
            return vec![QuitAction::ShutdownAudio];
        }
        let mut actions = vec![QuitAction::StopTabSoloThenShutdown];
        if phase == TabSoloPhase::RestorePending && !ext_ready {
            actions.push(QuitAction::Notify(NOTE_TAB_OFFLINE.to_owned()));
        }
        actions
    }

    /// タブを戻し終えた(ペインの `Next::Quit` が実行された)。
    pub fn tab_solo_restored(&mut self) -> Vec<QuitAction> {
        if !self.quitting || self.finishing {
            return Vec::new();
        }
        vec![QuitAction::ShutdownAudio]
    }

    /// タブのミュートを戻せなかった。終了を取りやめて知らせる(もう一度「終了」で頼み直せる)。
    pub fn tab_solo_restore_failed(&mut self) -> Vec<QuitAction> {
        if !self.quitting || self.finishing {
            return Vec::new();
        }
        self.quitting = false;
        vec![QuitAction::Notify(NOTE_TAB_FAILED.to_owned())]
    }

    /// ワーカーから、終わるときの警告(戻せないかもしれないアプリ)が届いた。1回だけログに残す。
    pub fn shutdown_warning(&mut self, message: &str) -> Vec<QuitAction> {
        self.warning = message.to_owned();
        let one_line = message.replace(['\n', '\r'], " ");
        vec![QuitAction::LogWarning(format!(
            "shutdown warning: {one_line}"
        ))]
    }

    /// 後始末が期限を過ぎた(取り消しではない。結果を待ち続ける)。
    pub fn shutdown_pending(&mut self) -> Vec<QuitAction> {
        vec![QuitAction::Notify(NOTE_AUDIO_PENDING.to_owned())]
    }

    /// 後始末の結果。成功なら終わり始める。失敗なら常駐を続けて知らせる(警告は捨てる: 頼み直しで出し直す)。
    pub fn shutdown_finished(&mut self, ok: bool) -> Vec<QuitAction> {
        if self.finishing {
            return Vec::new();
        }
        if !ok {
            self.quitting = false;
            self.warning.clear();
            return vec![QuitAction::Notify(NOTE_AUDIO_FAILED.to_owned())];
        }
        self.finishing = true;
        let mut actions = vec![QuitAction::CloseInputs];
        if self.warning.is_empty() {
            actions.push(QuitAction::CompleteNow);
        } else {
            // 入口を止めたあと、知らせを読める間だけアイコンを残す
            actions.push(QuitAction::Notify(self.warning.clone()));
            actions.push(QuitAction::CompleteAfter(SHUTDOWN_WARNING));
        }
        actions
    }
}

#[cfg(test)]
mod tests;
