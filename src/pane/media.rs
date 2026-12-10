//! アプリの行の再生バー(段階1e-3。SMTC)。Python 版 `pane.py` の `set_media`・`_apply_media`・
//! `_on_play`(アプリの分)・`_send_seek`(SMTC の分)にあたる。
//!
//! - SMTC の読み取りは、ペインを開いている間だけ届く(`smtc::SmtcService`)。開くたびに前の読み取りを捨てる
//!   (閉じている間の古い状態は出さない)。次の読み取りが届くまで、再生バーは出さず、命令も送らない。
//! - 結び付けるのは、普通のアプリの行だけ(ブラウザ・システム音・仮の親・組の見出し・タブの行には出さない)。
//! - 命令は `MediaCommand` として積み、窓の側が SMTC へ送る。番号と結果は、タブの命令と同じ道
//!   (`track_tab_command`・`tab_result`)で扱う(SMTC の番号は 1,000,001 から。拡張の番号と重ならない)。

use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

use super::playback::{PlayRow, Playback};
use super::tabs::{BROWSER_SYNTHETIC_KEY, is_browser};
use super::{Effect, Pane};
use crate::smtc::{MediaInfo, SmtcOp, match_media};

/// SMTC へ送ってほしい命令。
#[derive(Debug, Clone, PartialEq)]
pub struct MediaCommand {
    /// 行の key。
    pub key: String,
    pub aumid: String,
    pub op: SmtcOp,
    /// 送る時点の「再生しているもの」。SMTC の側で、変わっていたら送らない。
    pub track: (String, String),
}

impl MediaCommand {
    /// 結果の知らせに使う命令の名前。
    pub fn name(&self) -> &'static str {
        match self.op {
            SmtcOp::Seek(_) => "seek",
            SmtcOp::Play(true) => "play",
            SmtcOp::Play(false) => "pause",
            SmtcOp::Toggle => "play",
        }
    }
}

/// SMTC から返った失敗の理由を、行の下に出す文にする(Python 版の `failure_message` の SMTC の分)。
pub fn media_failure_message(op: &str, error: &str) -> String {
    match error {
        "ambiguous" => "同じアプリの再生が複数あって、どれに送るか決められません".to_owned(),
        "changed" => "再生しているものが変わったので、取り消しました".to_owned(),
        "refused" => "アプリが受け付けませんでした".to_owned(),
        "gone" => "再生が見つかりません(アプリが閉じたかも)".to_owned(),
        "timeout" => "アプリから応答がありません".to_owned(),
        "not seekable" => "このアプリはシークを受け付けません".to_owned(),
        "not started" => "再生の情報を読めていません".to_owned(),
        _ => super::tabs::failure_message(op, error),
    }
}

/// ペインが持つ、SMTC まわりの状態。
#[derive(Debug, Default)]
pub(super) struct MediaState {
    /// SMTC の窓口があるか(無ければ結び付けない)。
    enabled: bool,
    /// 最後に届いた読み取り(開くたびに捨てる)。
    list: Vec<MediaInfo>,
    /// 行 → 結び付いた再生。
    pub(super) bound: HashMap<String, MediaInfo>,
    pub(super) out: Vec<MediaCommand>,
}

impl Pane {
    /// SMTC の窓口を使う(ワーカーを始めたら、窓の側が呼ぶ)。
    pub fn set_media_enabled(&mut self, on: bool) {
        self.media.enabled = on;
    }

    /// SMTC の読み取りが届いた。開いていれば、行の再生バーをその場で直す。
    pub fn set_media(&mut self, media: Vec<MediaInfo>, now: Instant) -> Vec<Effect> {
        self.clock = now;
        self.media.list = media;
        if self.is_open() {
            self.apply_media(now);
            return vec![Effect::Redraw];
        }
        Vec::new()
    }

    /// 開くとき: 閉じている間の古い読み取りは出さない(次の読み取りを待つ)。
    pub(super) fn forget_media(&mut self) {
        self.media.list.clear();
        self.media.bound.clear();
    }

    /// 結び付けを決め直して、アプリの行の再生バーを直す(Python 版の `_apply_media`)。
    pub(super) fn apply_media(&mut self, now: Instant) {
        let ids: Vec<(String, BTreeSet<String>)> = self
            .rows
            .iter()
            .filter(|r| media_row(r))
            .map(|r| (r.key.clone(), r.ids.clone()))
            .collect();
        self.media.bound = if self.media.enabled {
            match_media(&ids, &self.media.list)
        } else {
            HashMap::new()
        };
        for row in &mut self.rows {
            if row.is_tab() || row.is_group {
                continue; // タブの行の再生バーは拡張から(1d)
            }
            let Some(m) = self.media.bound.get(&row.key) else {
                row.play = None;
                continue;
            };
            let pb = Playback::from_media(m);
            row.play = match row.play.take() {
                Some(mut play) => {
                    play.update(pb, now);
                    Some(play)
                }
                None => Some(PlayRow::new(pb, now)),
            };
        }
        self.clamp_scroll();
    }

    /// Space・▶(アプリの行): 切り替えを送る。向きは SMTC の側が、送る直前の本当の状態で決める
    /// (ペインの表示は古いことがある: Python 版 11/19 ユーザー報告)。表示は次の読み取りで変わる。
    pub(super) fn toggle_media(&mut self, index: usize) -> Vec<Effect> {
        let Some(row) = self.rows.get(index) else {
            return Vec::new();
        };
        if row.gone {
            return Vec::new();
        }
        let key = row.key.clone();
        let Some(m) = self.media.bound.get(&key) else {
            return Vec::new();
        };
        self.media.out.push(MediaCommand {
            aumid: m.aumid.clone(),
            track: m.track.clone(),
            key,
            op: SmtcOp::Toggle,
        });
        vec![Effect::Redraw]
    }

    /// アプリの行のシーク(絶対の位置)を積む。結び付いていなければ送らない。
    pub(super) fn push_media_seek(&mut self, key: &str, seconds: f64) {
        let Some(m) = self.media.bound.get(key) else {
            return;
        };
        self.media.out.push(MediaCommand {
            key: key.to_owned(),
            aumid: m.aumid.clone(),
            op: SmtcOp::Seek(seconds.max(0.0)),
            track: m.track.clone(),
        });
    }

    /// その行が SMTC と結び付いているか。
    pub(super) fn media_bound(&self, key: &str) -> Option<&MediaInfo> {
        self.media.bound.get(key)
    }

    /// 送ってほしい SMTC の命令を取り出す(窓の側が送る)。
    pub fn take_media_commands(&mut self) -> Vec<MediaCommand> {
        std::mem::take(&mut self.media.out)
    }
}

/// SMTC と結び付けてよい行か: 普通のアプリの行だけ(Python 版と同じく、消えた行・システム音・ブラウザ・仮の親は除く)。
fn media_row(r: &super::PaneRow) -> bool {
    !r.is_tab()
        && !r.is_group
        && !r.gone
        && !r.is_system
        && r.key != BROWSER_SYNTHETIC_KEY
        && !is_browser(&r.name, &r.exe)
}

impl Playback {
    /// SMTC の読み取りから(ライブの区別は無い。長さが分からなければ Unknown)。
    pub fn from_media(m: &MediaInfo) -> Self {
        Playback {
            playing: m.playing,
            position: m.position,
            duration: m.duration,
            seekable: m.seekable,
            enabled: true,
            ident: format!("{}\u{1F}{}", m.track.0, m.track.1),
            advancing: None,
        }
    }
}
