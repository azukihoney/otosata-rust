//! 音声ワーカー(段階1a-2)。Python 版 `audio_worker.py` の、ソロ・出力先・タブに関係しない部分。
//!
//! - Core Audio(の代わりの `Backend`)は、ワーカーのスレッドで作って使って捨てる(SPEC §1)。
//!   `Backend` は `Send` でなくてよい: 作るのもワーカーのスレッドの中だから。
//! - GUI の側(`AudioService`)は、ワーカーを待たない。命令をキューに積み、結果は「届いたよ」の合図
//!   (`notify`。本番では制御用の窓への `PostMessageW`)を受けてから `pump()` で受け取る。
//! - 期限を過ぎても、COM の呼び出しを取り消したことにはしない。遅れて届いた結果も受け取る。
//!   送り直しもしない。
//!
//! 段階2a で、全体の音量(行の key が `MASTER_KEY` の音量・ミュート)と出力先の切り替え(`Op::Device`)を足した。
//! 段階2b 以降で、ソロ・戻す予定をここへ足す(`AudioEngine` が持つ)。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::audio::{AppInfo, AudioFrame, Device, MASTER_KEY, Master, SessionValue};

/// GUI が結果を待つ長さ。過ぎたら「結果を確認中」にするが、取り消しはしない。
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
/// 命令のキューの上限。満杯なら GUI を待たせずに失敗を返す。
pub const QUEUE_LIMIT: usize = 64;
/// ソロ中・引継ぎの予定がある間、背景で取り直す間隔(段階2c)。
pub const BACKGROUND_POLL: Duration = Duration::from_secs(1);

pub const ERR_EXPIRED: &str = "待ち時間を超えたため、この操作は実行しませんでした";
pub const ERR_INCOMPLETE: &str = "操作を完了できませんでした。復元が必要な記録は保持しています";
pub const ERR_UNKNOWN: &str = "音声の状態を確認できませんでした。操作結果を再確認してください";
pub const ERR_BUSY: &str = "操作が混み合っています";
pub const ERR_LATE: &str = "音声処理の応答が遅れています。結果を確認中です";
pub const ERR_UNAVAILABLE: &str = "音声処理を開始できませんでした";
pub const ERR_SHUTTING_DOWN: &str = "終了時の復元を確認中です";
pub const ERR_ENDPOINT_CHANGED: &str = "対象の出力先が変わりました";
pub const ERR_SESSIONS_CHANGED: &str = "対象の音声セッションが変わりました";
pub const ERR_CLEANUP: &str = "音声処理の終了を確認できませんでした";
pub const ERR_NOT_SOLO: &str = "この行ではソロにできません";
pub const ERR_TAB_GENERATION: &str = "タブ例外の世代が変わりました";
pub const ERR_TAB_OWNERSHIP: &str = "ブラウザを戻すための所有記録がありません";

/// Core Audio の窓口。本番は COM で、テストとデモは偽物。どれもワーカーのスレッドだけから呼ぶ。
/// `Err` は「何が起きたか分からない」(Python 版の例外)。`Ok(false)` は「書けなかったと分かっている」。
pub trait Backend {
    /// 今の出力先・行・セッションを読む。
    fn capture(&mut self) -> Result<AudioFrame, String>;
    /// token のセッションの今の値。消えていれば `Ok(None)`。
    fn session_value(&mut self, token: &str) -> Result<Option<SessionValue>, String>;
    fn set_session_volume(&mut self, token: &str, volume: f32) -> Result<bool, String>;
    fn set_session_mute(&mut self, token: &str, muted: bool) -> Result<bool, String>;
    fn read_devices(&mut self) -> Result<Vec<Device>, String>;
    /// 全体の音量・ミュートを書く。`endpoint` は要求を作ったときに GUI が見ていた出力先。
    /// 今の既定がそれと違えば、別の機器へは書かずに `Ok(false)`(Python 版の `set_master_for`)。
    fn set_master(&mut self, endpoint: &str, write: MasterWrite) -> Result<bool, String>;
    /// 既定の出力先を切り替える(3つの役割をまとめて)。
    fn set_default_device(&mut self, id: &str) -> Result<bool, String>;
    /// 行ごとのピーク(0〜1)と、全体のピーク。
    fn peaks(&mut self) -> Result<(HashMap<String, f32>, f32), String>;
    /// 直近の取得に無く、`owned` にも無いセッションの参照を捨てる。
    fn release_unused(&mut self, owned: &HashSet<String>);
    /// 全部の参照を捨てる。COM の後始末を確かめられなければ `Err`。
    fn close(&mut self) -> Result<(), String>;
}

/// ワーカーのスレッドの中で Backend を作る関数。COM の初期化もこの中で行う。
pub type Factory = Box<dyn FnOnce() -> Result<Box<dyn Backend>, String> + Send>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PollKind {
    State,
    Devices,
    Peaks,
}

/// 全体の音量への書き込み。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MasterWrite {
    Volume(f32),
    Mute(bool),
}

/// ワーカーへの頼みごと。
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Poll(PollKind),
    Volume(f32),
    Mute(bool),
    /// 既定の出力先をこの機器 ID へ切り替える(行の key は `MASTER_KEY`)。
    Device(String),
    /// その行だけを鳴らす(同じ行がソロ中なら解く。段階2b)。
    Solo,
    /// ソロを解く。
    Unsolo,
    /// タブの例外(段階2e): ソロで黙らせたブラウザを、1つのタブだけ聞くために一時的に外す(`muted` false)・
    /// 黙らせ直す(true)。行の key はブラウザ。`generation` はペインが見ていたソロの世代。
    TabMute {
        generation: u64,
        muted: bool,
    },
    /// 拡張がタブのミュートを戻し終えた(段階2e)。ブラウザへの自動の書き込みの守り(`tab_guard`)を外す。
    TabReady(u64),
    Shutdown,
}

impl Op {
    fn is_poll(&self) -> bool {
        matches!(self, Op::Poll(_))
    }

    /// エラーを種類ごとに覚えるときの名前(Python 版の `req.op`)。
    fn label(&self) -> &'static str {
        match self {
            Op::Poll(PollKind::State) => "poll-state",
            Op::Poll(PollKind::Devices) => "poll-devices",
            Op::Poll(PollKind::Peaks) => "poll-peaks",
            Op::Volume(_) => "volume",
            Op::Mute(_) => "mute",
            Op::Device(_) => "device",
            Op::Solo => "solo",
            Op::Unsolo => "unsolo",
            Op::TabMute { .. } => "tab-mute",
            Op::TabReady(_) => "tab-ready",
            Op::Shutdown => "shutdown",
        }
    }
}

/// キューに積む要求。COM の参照は含めない。
#[derive(Debug, Clone, PartialEq)]
pub struct AudioRequest {
    pub id: u64,
    pub op: Op,
    /// 行の key(ポーリングと終了では空)。
    pub key: String,
    /// 要求を作ったときに GUI が見ていた出力先。
    pub endpoint: String,
    /// 要求を作ったときに GUI が見ていた (token, key) の一覧。書く直前に、今のものと同じかを確かめる。
    pub targets: Vec<(String, String)>,
    pub deadline: Instant,
}

/// 実行してみて、なぜ失敗したか。
#[derive(Debug, Clone, PartialEq)]
pub enum ExecError {
    /// 書く前に分かった食い違い(Python 版の ValueError)。書いていない。
    Rejected(String),
    /// 何が起きたか分からない(Python 版のそのほかの例外)。
    Unknown(String),
}

/// ソロの所有記録1つ(Python 版の `Undo`)。Otosata がソロのために書いたセッションと、戻す値。
/// COM の参照は持たない(書く先は token で、ワーカーの中の Backend が持つ)。
#[derive(Debug, Clone, PartialEq)]
pub struct Undo {
    /// ソロの前の値(戻すときにこの値へ書く)。
    pub original: bool,
    /// ソロで書いた値。今もこの値なら、ほかの誰も触っていない(戻してよい)。
    pub written: bool,
    pub key: String,
    pub endpoint: String,
    /// 再起動をまたぐ系統(SessionIdentifier)。引継ぎで使う。
    pub identifier: String,
    /// どのソロ(世代)の記録か。
    pub generation: u64,
    /// 書いたあと読み直して、書いた値になっていると確かめた。
    pub confirmed: bool,
    /// 再起動した後のセッションへ引き継いだ記録(段階2c)。
    pub inherited: bool,
}

/// 再起動したアプリへ、ソロのミュートを引き継ぐための予定(Python 版の `RestoreFamily`。段階2c)。
///
/// ソロで黙らせたアプリが再起動すると、Windows では別のセッション(別の token)になる。同じ exe・同じ系統
/// (SessionIdentifier)・同じ出力先のセッションが、ソロで黙らせた値(ミュート)のまま現れたら、それも
/// 「Otosata が黙らせたもの」として引き継ぎ、ソロの解除で戻す。COM の参照は持たない。
#[derive(Debug, Clone, PartialEq)]
pub struct RestoreFamily {
    pub key: String,
    pub endpoint: String,
    pub identifier: String,
    pub generation: u64,
    /// 警告に出すアプリの名前。
    pub name: String,
    /// ソロのときに黙らせた、元のセッション(全部が消えたら「再起動した」と見る)。
    pub roots: BTreeSet<String>,
    /// ソロのときにあったセッション全部(引き継がない)。
    pub initial: HashSet<String>,
    /// 自動の引継ぎを止めた理由(空なら止めていない)。直接の所有記録の戻しは続ける。
    pub blocked: String,
    /// ソロの解除を頼まれた(引き継いだものを、取得のたびに戻してよい)。
    pub released: bool,
    /// 元のセッションが全部消えたと確かめた。
    pub departed: bool,
    /// 引き継いだものを戻せた。
    pub fulfilled: bool,
    /// 引き継いだ token。
    pub claimed: BTreeSet<String>,
    /// 引き継がないと決めた token(最初に見たときミュートでなかった など)。
    pub excluded: HashSet<String>,
}

impl RestoreFamily {
    fn matches(&self, u: &Undo) -> bool {
        (&self.key, &self.endpoint, &self.identifier, self.generation)
            == (&u.key, &u.endpoint, &u.identifier, u.generation)
    }
}

/// ログにはアプリの exe 名だけを書く(フルパスは書かない。Python 版の `_app_name`)。
fn app_name(key: &str) -> &str {
    if key.is_empty() {
        "-"
    } else {
        key.rsplit(['\\', '/']).next().unwrap_or(key)
    }
}

/// 行の key が exe のフルパスか(Python 版の `os.path.isabs`)。`name:`・`pid:`・システム音のような弱い key は
/// 同じアプリだと言い切れないので、引継ぎに使わない。
fn is_abs_path(key: &str) -> bool {
    let b = key.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || key.starts_with("\\\\")
}

pub const NOTE_RESTORE_FAILED: &str = "ミュートの復元を確認できません。記録を保持しています";
pub const NOTE_BLOCKED: &str =
    "再起動後のミュートを自動で戻せません。アプリの M で確認してください";
pub const NOTE_FULFILLED: &str = "再起動後のミュートを戻しました";
pub const NOTE_CLAIMED: &str = "再起動後のミュートも、ソロ解除時に戻します";
/// 出力先から戻って、ミュートを戻せた(ペインは一度見せたら隠す)。
pub const RETURN_NOTE: &str = "出力先が戻ったので、ミュートを戻しました";
pub const RETURN_FAILED_NOTE: &str =
    "出力先が戻りましたが、ミュートの復元を確認できません。行の M で確認してください";

/// 同期の処理の本体。Backend とこれは、ワーカーのスレッドからだけ使う。
///
/// 段階2b でソロを足した。決まり(Python 版で11月に詰めたもの):
/// - 戻すのは、Otosata がソロのために書いたセッションだけ(`undo`)。ソロ中にほかで変えられた値は上書きしない。
/// - 所有記録は「確かめられた結果」でだけ消す。書いたあと例外・読めない、は記録を残し、次の解除で読み直す。
/// - 戻しきれなければ、ソロは解けていない(`solo_key` を残す)。次のソロへ付け替えもしない。
/// - 要求の後に生まれたセッションは黙らせない(要求を作ったときの token だけ)。
///
/// 段階2c で、再起動したアプリへの引継ぎ(`families`)を足した。決まり:
/// - 引き継ぐのは、同じ key(exe のフルパス)・同じ系統・同じ出力先で、元のセッションが全部消えたと
///   確かめられたあとに、最初に見たときからミュートだったものだけ。
/// - ソロ中は記録するだけで書かない。解除の後に戻す。自動の戻しは1つの token に1回だけ。
/// - 外で解除された・手で M を押した・新しいソロが同じものを持った・最初の所有が曖昧、なら自動の引継ぎを止める
///   (`blocked`)。止めたことは知らせに出す。
pub struct AudioEngine {
    backend: Box<dyn Backend>,
    /// ソロ中の行の key。戻しきるまで残る。
    pub solo_key: Option<String>,
    /// ソロを始めた出力先(替わったらペインが解く。段階2d)。
    pub solo_endpoint: String,
    /// token → 所有記録。並びを決めておく(戻す順が毎回同じになるように)。
    pub undo: BTreeMap<String, Undo>,
    /// ソロの世代(始めるたびに1つ進む)。
    pub generation: u64,
    /// 再起動したアプリへの引継ぎの予定(段階2c)。
    pub families: Vec<RestoreFamily>,
    /// タブの例外の準備中・戻し中のブラウザの key → 世代(段階2e で使う。その間はブラウザへ自動で書かない)。
    pub tab_guard: HashMap<String, u64>,
    /// タブの例外でブラウザのミュートを外したままの key → 世代(段階2e)。
    pub tab_unmuted: HashMap<String, u64>,
    /// token → 最初に見たときのミュート(最初に鳴っていたものは、あとでミュートになっても引き継がない)。
    first_seen: HashMap<String, bool>,
    /// 戻す途中の知らせ(上の段に出す)。
    pub restore_note: String,
    /// 解除を頼まれた(戻しきったら solo_key を消す)。
    restore_requested: bool,
    /// 自動で戻そうとした token(同じものを取得のたびに書き直さない)。
    attempted: HashSet<String>,
    /// 引継ぎを待っている理由の詳しい文(取得のたびに作り直す)。
    restore_detail: String,
    /// 出力先から戻ったときの知らせ(段階2d)。
    return_note: String,
    /// 別の出力先にいる間に解いたもの((元の出力先, key, 系統) → 世代)。戻ったときに一度だけ確かめる(段階2d)。
    /// COM の参照は持たない。
    pub return_checks: BTreeMap<(String, String, String), u64>,
    /// 直近の取得の出力先。
    capture_endpoint: String,
    /// GUI へ渡すログ(ワーカーはファイルに触らない)。
    log: Vec<String>,
}

impl AudioEngine {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        AudioEngine {
            backend,
            solo_key: None,
            solo_endpoint: String::new(),
            undo: BTreeMap::new(),
            generation: 0,
            families: Vec::new(),
            tab_guard: HashMap::new(),
            tab_unmuted: HashMap::new(),
            first_seen: HashMap::new(),
            restore_note: String::new(),
            restore_requested: false,
            attempted: HashSet::new(),
            restore_detail: String::new(),
            return_note: String::new(),
            return_checks: BTreeMap::new(),
            capture_endpoint: String::new(),
            log: Vec::new(),
        }
    }

    fn info(&mut self, text: String) {
        self.log.push(text);
    }

    /// たまったログを取り出す。
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// 背景で取り直すべきか(ソロ中・引継ぎの予定がある間。Python 版の packet の monitoring)。
    pub fn monitoring(&self) -> bool {
        self.solo_key.is_some() || !self.families.is_empty() || !self.return_checks.is_empty()
    }

    fn family_for(&self, u: &Undo) -> Option<usize> {
        self.families.iter().position(|f| f.matches(u))
    }

    /// 自動の引継ぎを止める(理由は最初の1つを残す)。
    fn block(&mut self, fi: usize, reason: &str) {
        if self.families[fi].blocked.is_empty() {
            self.families[fi].blocked = reason.to_owned();
            let g = self.families[fi].generation;
            self.info(format!(
                "solo restore blocked: generation={g} reason={reason}"
            ));
        }
    }

    /// 取得のたびに、ワーカーのスレッドだけで、元のセッションが消えたか・後継が現れたかを見る
    /// (Python 版の `_reconcile`)。完全な列挙と、持ち続けている参照の両方で確かめる。
    fn reconcile(&mut self, frame: &AudioFrame) {
        self.restore_detail.clear();
        for s in &frame.sessions {
            self.first_seen.entry(s.token.clone()).or_insert(s.muted);
        }
        if !frame.complete || frame.endpoint.is_empty() {
            return; // 欠けた列挙・出力先なしでは、消えたとも現れたとも決めない
        }
        for fi in 0..self.families.len() {
            if !self.families[fi].blocked.is_empty() {
                continue;
            }
            let f = self.families[fi].clone();
            if f.endpoint != frame.endpoint {
                self.restore_detail = "元の出力先の取得を待っています".to_owned();
                continue;
            }
            // 後のソロが持った値へ、古い元の値を重ねない。
            if self.undo.values().any(|u| {
                (&u.key, &u.endpoint, &u.identifier) == (&f.key, &f.endpoint, &f.identifier)
                    && u.generation != f.generation
            }) {
                self.block(fi, "new solo ownership overlaps");
                continue;
            }
            let current: Vec<&SessionValue> = frame
                .sessions
                .iter()
                .filter(|s| s.key == f.key && s.identifier == f.identifier)
                .collect();
            if current.is_empty() && frame.sessions.iter().any(|s| s.key == f.key) {
                self.restore_detail = "セッションの識別子が一致しません".to_owned();
            }
            for s in &current {
                if !s.muted && !f.roots.contains(&s.token) && !f.claimed.contains(&s.token) {
                    self.families[fi].excluded.insert(s.token.clone());
                }
            }
            // 元のセッションを、持ち続けている参照で読む。読めなければ消えたとはしない(機器の無効化など)。
            let mut roots = Vec::new();
            let mut unknown = false;
            for t in &f.roots {
                match self.backend.session_value(t) {
                    Ok(v) => roots.push(v),
                    Err(_) => unknown = true,
                }
            }
            if unknown {
                continue;
            }
            if roots.iter().any(Option::is_some) {
                // 元のセッションがまだいる。外で解除されたら、引き継がない
                // (タブの例外で Otosata が一時的に外したのは、外の解除と取り違えない。段階2e)。
                if !self.tab_guard.contains_key(&f.key)
                    && self.tab_unmuted.get(&f.key) != Some(&f.generation)
                    && roots.iter().flatten().any(|s| !s.muted)
                {
                    self.block(fi, "external unmute");
                }
                continue;
            }
            if f.roots
                .iter()
                .any(|t| self.undo.get(t).is_some_and(|u| !u.confirmed))
            {
                self.block(fi, "unconfirmed write disappeared");
                continue;
            }
            if !f.departed {
                self.families[fi].departed = true;
                self.info(format!(
                    "solo restore deferred: generation={}",
                    f.generation
                ));
            }
            let tokens: Vec<(String, bool)> =
                current.iter().map(|s| (s.token.clone(), s.muted)).collect();
            for (token, muted) in tokens {
                let fam = &self.families[fi];
                if fam.initial.contains(&token)
                    || fam.claimed.contains(&token)
                    || fam.excluded.contains(&token)
                {
                    continue;
                }
                if !muted || !self.first_seen.get(&token).copied().unwrap_or(false) {
                    self.families[fi].excluded.insert(token);
                    continue;
                }
                if self.undo.contains_key(&token) {
                    self.block(fi, "token already owned");
                    break;
                }
                self.undo.insert(
                    token.clone(),
                    Undo {
                        original: false,
                        written: true,
                        key: f.key.clone(),
                        endpoint: f.endpoint.clone(),
                        identifier: f.identifier.clone(),
                        generation: f.generation,
                        confirmed: true,
                        inherited: true,
                    },
                );
                self.families[fi].claimed.insert(token);
                self.info(format!(
                    "solo ownership inherited: generation={} count=1",
                    f.generation
                ));
            }
            // ソロ中は記録だけ引き継ぐ。解除の後でも、タブの戻しが済むまでは書かない。
            let fam = &self.families[fi];
            if fam.released && !self.tab_guard.contains_key(&fam.key) {
                let claimed: Vec<String> = fam.claimed.iter().cloned().collect();
                for token in claimed {
                    if let Some(u) = self.undo.get(&token).cloned() {
                        self.restore_one(&token, &u, true);
                    }
                }
            }
        }
    }

    /// 1つの所有記録を戻す。消えた・ほかで変えられたと確かめられたら、書かずに記録を消す。
    /// 何が起きたか分からなければ(読めない・書いたあと例外)、記録を残す。
    fn restore_one(&mut self, token: &str, u: &Undo, automatic: bool) {
        let fi = self.family_for(u);
        let app = app_name(&u.key).to_owned();
        let current = match self.backend.session_value(token) {
            Ok(c) => c,
            Err(_) => {
                self.info(format!(
                    "solo restore unknown: generation={} app={app}",
                    u.generation
                ));
                return;
            }
        };
        if let Some(c) = &current
            && !u.inherited
            && c.muted != u.written
            && c.muted == u.original
            && self.tab_unmuted.get(&u.key) == Some(&u.generation)
        {
            // タブの例外で Otosata が外したまま解く(出力先が替わって止めた例外。段階2e)。もう元の値なので書かない。
            self.info(format!(
                "solo restore skip: generation={} app={app} reason=exception-unmuted inherited=false",
                u.generation
            ));
            self.undo.remove(token);
            return;
        }
        let current = match current {
            Some(c) if c.muted == u.written => c,
            other => {
                // 消えた・ほかで変えられたと確かめられた。書かずに記録を消す。
                // 手確認で追えるように、戻さなかった理由を残す(11/21 PC-A)
                let gone = other.is_none();
                let reason = if gone { "gone" } else { "changed" };
                self.info(format!(
                    "solo restore skip: generation={} app={app} reason={reason} inherited={}",
                    u.generation, u.inherited
                ));
                self.undo.remove(token);
                if let Some(fi) = fi {
                    if gone && !u.confirmed {
                        self.block(fi, "unconfirmed write disappeared");
                    } else if gone && !u.inherited {
                        self.families[fi].departed = true;
                    }
                    if !gone {
                        self.families[fi].excluded.insert(token.to_owned());
                        if u.inherited && self.attempted.contains(token) {
                            self.families[fi].fulfilled = true;
                        } else {
                            self.block(fi, "external unmute");
                        }
                    }
                }
                return;
            }
        };
        if (current.key.as_str(), current.identifier.as_str())
            != (u.key.as_str(), u.identifier.as_str())
        {
            return; // token が一致しても、同じものと確かめられなければ書かない
        }
        if let Some(fi) = fi {
            let f = &self.families[fi];
            let guarded = self.tab_guard.contains_key(&f.key);
            // 止めた(blocked)のは後継への自動の戻しだけ。直接の所有記録の戻しは続ける。
            if (!f.blocked.is_empty() || guarded) && (u.inherited || guarded) {
                return;
            }
        }
        if automatic && self.attempted.contains(token) {
            return; // 自動の戻しの失敗は、取得のたびに書き直さない(明示の解除だけ再試行する)
        }
        self.attempted.insert(token.to_owned());
        let after = self
            .backend
            .set_session_mute(token, u.original)
            .and_then(|_| self.backend.session_value(token));
        let after = match after {
            Ok(a) => a,
            Err(_) => {
                // 書けた後の例外もありうる。記録を残し、次に読んで確かめる。
                self.info(format!(
                    "solo restore unknown: generation={} app={app}",
                    u.generation
                ));
                return;
            }
        };
        // 書いた後にセッションが消えた(gone)は、元の値へ戻ったことの確認ではない(11/21 査読 R5)。
        let result = match &after {
            None => "gone",
            Some(a) if a.muted == u.original => "confirmed",
            Some(_) => "mismatch",
        };
        self.info(format!(
            "solo restore write: generation={} app={app} result={result} inherited={} automatic={automatic}",
            u.generation, u.inherited
        ));
        // 別の出力先にいる間に解いた(元の出力先を離れたあとの解除)。古い参照では「鳴る」と読めても、
        // 元の出力先へ戻ったときに Windows がミュートを覚えていることがある(11/21 PC-A)。戻ったときに一度だけ確かめる。
        if let Some(a) = &after
            && !a.muted
            && u.confirmed
            && u.written
            && !u.original
            && !u.identifier.is_empty()
            && !self.capture_endpoint.is_empty()
            && self.capture_endpoint != u.endpoint
        {
            self.return_checks.insert(
                (u.endpoint.clone(), u.key.clone(), u.identifier.clone()),
                u.generation,
            );
        }
        if after.as_ref().is_none_or(|a| a.muted == u.original) {
            self.undo.remove(token);
            if let Some(fi) = fi
                && u.inherited
                && after.is_some()
            {
                self.families[fi].fulfilled = true;
                self.info(format!(
                    "solo restore confirmed: generation={} count=1",
                    u.generation
                ));
            }
        }
    }

    /// 上の段に出す知らせを決める(Python 版の `_update_note`)。
    fn update_note(&mut self) {
        let waiting = self
            .families
            .iter()
            .filter(|f| f.departed && !f.fulfilled && f.claimed.is_empty() && f.blocked.is_empty())
            .count();
        let blocked = self.families.iter().any(|f| !f.blocked.is_empty());
        let failed = self
            .undo
            .iter()
            .any(|(t, u)| u.inherited && self.attempted.contains(t));
        let mut note = if failed {
            NOTE_RESTORE_FAILED.to_owned()
        } else if blocked {
            NOTE_BLOCKED.to_owned()
        } else if !self.restore_detail.is_empty() {
            format!("ミュートの復元待ち: {}", self.restore_detail)
        } else if waiting > 0 {
            format!("音声が現れたらミュートを戻します（{waiting}件）")
        } else if self.families.iter().any(|f| f.fulfilled) {
            NOTE_FULFILLED.to_owned()
        } else if self.families.iter().any(|f| !f.claimed.is_empty()) {
            NOTE_CLAIMED.to_owned()
        } else {
            self.return_note.clone()
        };
        if !self.return_note.is_empty() && self.return_note != note {
            note = format!("{note} / {}", self.return_note);
        }
        self.restore_note = note;
    }

    /// 終了するときの警告(戻せないかもしれないアプリの名前)。無ければ空(Python 版の `shutdown_warning`)。
    pub fn shutdown_warning(&self) -> String {
        let names: BTreeSet<&str> = self
            .families
            .iter()
            .filter(|f| !f.blocked.is_empty() || (f.departed && !f.fulfilled))
            .map(|f| f.name.as_str())
            .collect();
        if names.is_empty() {
            String::new()
        } else {
            let list: Vec<&str> = names.into_iter().collect();
            format!(
                "{} のミュートが残るかもしれません。アプリの行の M で外せます",
                list.join("、")
            )
        }
    }

    /// 元の出力先へ戻ってきたら、別の出力先にいる間に解いたセッションを一度だけ確かめ、ミュートなら戻す
    /// (Python 版の `_check_returned_endpoint`)。成否にかかわらず、自動で試すのは1回だけ。書いたら true。
    fn check_returned_endpoint(&mut self, frame: &AudioFrame) -> bool {
        if frame.endpoint.is_empty() || !frame.complete {
            return false;
        }
        let mut changed = false;
        let checks: Vec<((String, String, String), u64)> = self
            .return_checks
            .iter()
            .map(|(k, g)| (k.clone(), *g))
            .collect();
        for (identity, generation) in checks {
            let (endpoint, key, identifier) = &identity;
            if *endpoint != frame.endpoint {
                continue;
            }
            let muted: Vec<String> = frame
                .sessions
                .iter()
                .filter(|s| (&s.key, &s.identifier) == (key, identifier))
                .filter(|s| s.muted)
                .map(|s| s.token.clone())
                .collect();
            let seen = frame
                .sessions
                .iter()
                .any(|s| (&s.key, &s.identifier) == (key, identifier));
            if !seen {
                continue; // 機器だけ戻って、アプリがまだ現れていない: 待つ
            }
            self.return_checks.remove(&identity);
            let mut ok = true;
            for token in &muted {
                changed = true;
                let confirmed = self
                    .backend
                    .set_session_mute(token, false)
                    .and_then(|written| Ok((written, self.backend.session_value(token)?)));
                ok = matches!(confirmed, Ok((true, Some(c)))
                    if (&c.key, &c.identifier) == (key, identifier) && !c.muted)
                    && ok;
            }
            self.info(format!(
                "solo endpoint return: generation={generation} app={} observed={} writes={} ok={ok}",
                app_name(key),
                if muted.is_empty() { "unmuted" } else { "muted" },
                muted.len()
            ));
            if !ok {
                self.return_note = RETURN_FAILED_NOTE.to_owned();
            } else if !muted.is_empty() && !self.return_note.contains("確認できません") {
                self.return_note = RETURN_NOTE.to_owned();
            }
        }
        changed
    }

    pub fn capture(&mut self) -> Result<AudioFrame, String> {
        let frame = self.backend.capture()?;
        self.capture_endpoint = frame.endpoint.clone();
        let returned_write = self.check_returned_endpoint(&frame);
        self.reconcile(&frame);
        // 所有記録の token と、引継ぎの元のセッションの参照は捨てない(消えたかどうかを読んで確かめる)。
        let mut owned: HashSet<String> = self.undo.keys().cloned().collect();
        for f in &self.families {
            owned.extend(f.roots.iter().cloned());
        }
        self.backend.release_unused(&owned);
        if self.restore_requested && self.undo.is_empty() {
            self.solo_key = None;
        }
        self.update_note();
        // 自動の戻しで値が変わった場合も、表示には読み直した値を渡す。
        if returned_write
            || self
                .families
                .iter()
                .any(|f| f.released && !f.claimed.is_empty())
        {
            return self.backend.capture();
        }
        Ok(frame)
    }

    /// ソロを解く(Python 版の `restore`)。戻しきれたら true。読めない・書けないものは記録を残して false。
    pub fn restore(&mut self) -> Result<bool, String> {
        // 取得を挟まない解除・終了でも、後継を見つける。
        let frame = match self.capture() {
            Ok(f) => Some(f),
            Err(e) if !self.undo.is_empty() => return Err(e),
            Err(_) => None, // 予定だけなら、取得の失敗は解除を妨げない
        };
        if frame.as_ref().is_some_and(|f| !f.complete) && !self.undo.is_empty() {
            return Ok(false); // 列挙が途中で欠けた: 消えたと決めつけない
        }
        self.restore_requested = true;
        let same = frame
            .as_ref()
            .is_some_and(|f| f.endpoint == self.solo_endpoint);
        self.info(format!(
            "solo release: generation={} owned={} families={} endpoint_same={same}",
            self.generation,
            self.undo.len(),
            self.families.len()
        ));
        for f in &mut self.families {
            f.released = true;
        }
        let owned: Vec<(String, Undo)> = self
            .undo
            .iter()
            .map(|(t, u)| (t.clone(), u.clone()))
            .collect();
        for (token, u) in owned {
            self.restore_one(&token, &u, false);
        }
        let guard = self.tab_guard.clone();
        self.families
            .retain(|f| f.departed || !f.blocked.is_empty() || guard.contains_key(&f.key));
        if self.undo.is_empty() {
            self.solo_key = None;
            self.tab_unmuted.clear();
        }
        self.update_note();
        Ok(self.undo.is_empty())
    }

    /// 書く直前に、要求を作ったときの出力先とセッションが今も同じかを確かめる(SPEC §4)。
    /// 同じ exe でも、再起動した新しいセッションは token が違うので、古い要求は通さない。
    fn check(req: &AudioRequest, frame: &AudioFrame) -> Result<(), ExecError> {
        if frame.endpoint.is_empty() || req.endpoint != frame.endpoint {
            return Err(ExecError::Rejected(ERR_ENDPOINT_CHANGED.to_owned()));
        }
        // 全体の音量と出力先の切り替えは、セッションではなく出力先へ書く(出力先が同じかだけを見る)。
        if req.key == MASTER_KEY || matches!(req.op, Op::Device(_)) {
            return Ok(());
        }
        let expected: HashSet<&str> = req
            .targets
            .iter()
            .filter(|(_, key)| *key == req.key)
            .map(|(token, _)| token.as_str())
            .collect();
        let actual: HashSet<&str> = frame
            .sessions
            .iter()
            .filter(|s| s.key == req.key)
            .map(|s| s.token.as_str())
            .collect();
        if expected.is_empty() || expected != actual {
            return Err(ExecError::Rejected(ERR_SESSIONS_CHANGED.to_owned()));
        }
        Ok(())
    }

    /// ミュートを書いて、読み直して確かめる。
    fn set_mute(&mut self, token: &str, value: bool) -> Result<bool, String> {
        self.backend.set_session_mute(token, value)?;
        let now = self.backend.session_value(token)?;
        Ok(now.is_some_and(|v| v.muted == value))
    }

    /// ソロを始める(Python 版の `_solo`)。同じ行ならソロを解く。別の行なら、前のソロを戻してから付け替える。
    fn solo(&mut self, req: &AudioRequest) -> Result<bool, ExecError> {
        if self.solo_key.as_deref() == Some(req.key.as_str()) {
            return self.restore().map_err(ExecError::Unknown);
        }
        if !self.restore().map_err(ExecError::Unknown)? {
            return Ok(false); // 前のソロを戻しきれない: 付け替えない
        }
        // 前のソロを戻した後の値で、次の所有記録を作る。
        let frame = self.capture().map_err(ExecError::Unknown)?;
        Self::check(req, &frame)?;
        self.families
            .retain(|f| !f.fulfilled || !f.blocked.is_empty());
        self.generation += 1;
        self.tab_unmuted.clear();
        self.restore_requested = false;
        self.solo_key = Some(req.key.clone());
        self.solo_endpoint = frame.endpoint.clone();
        // 要求の後に生まれたセッションは黙らせない(要求を作ったときに GUI が見ていた token だけ)。
        let expected: HashSet<&str> = req.targets.iter().map(|(t, _)| t.as_str()).collect();
        let mut ok = true;
        for s in frame
            .sessions
            .iter()
            .filter(|s| expected.contains(s.token.as_str()))
        {
            let target = s.key != req.key; // ソロの行は鳴らす、ほかは黙らせる
            if s.muted == target {
                continue;
            }
            let undo = Undo {
                original: s.muted,
                written: target,
                key: s.key.clone(),
                endpoint: frame.endpoint.clone(),
                identifier: s.identifier.clone(),
                generation: self.generation,
                confirmed: false,
                inherited: false,
            };
            self.undo.insert(s.token.clone(), undo.clone());
            if !matches!(self.set_mute(&s.token, target), Ok(true)) {
                ok = false;
            }
            // 失敗でも実際には変わっているかもしれない。読めたときだけ所有を確かにする(読めなければ残す)。
            match self.backend.session_value(&s.token) {
                Ok(None) => {
                    self.undo.remove(&s.token);
                }
                Ok(Some(c)) if c.muted == s.muted => {
                    self.undo.remove(&s.token);
                }
                Ok(Some(c)) if c.muted == target => {
                    self.undo.insert(
                        s.token.clone(),
                        Undo {
                            confirmed: true,
                            ..undo
                        },
                    );
                }
                _ => {}
            }
        }
        // 黙らせたアプリごとに、再起動したときの引継ぎの予定を作る(exe のフルパスの行だけ)。
        for s in &frame.sessions {
            let Some(u) = self.undo.get(&s.token).cloned() else {
                continue;
            };
            if !u.written || u.original || !is_abs_path(&u.key) {
                continue;
            }
            if self.families.iter().any(|f| {
                (&f.key, &f.endpoint, &f.identifier) == (&u.key, &u.endpoint, &u.identifier)
                    && f.generation == self.generation
            }) {
                continue;
            }
            let roots: BTreeSet<String> = frame
                .sessions
                .iter()
                .filter(|c| (&c.key, &c.identifier) == (&u.key, &u.identifier))
                .map(|c| c.token.clone())
                .collect();
            // 系統が分からない・列挙が欠けた・同じ系統の中に持てなかったものがある: 最初の所有が曖昧。
            let conflict = u.identifier.is_empty()
                || !frame.complete
                || roots
                    .iter()
                    .any(|t| self.undo.get(t).is_none_or(|o| !o.confirmed));
            let name = frame
                .apps
                .iter()
                .find(|a| a.key == u.key)
                .map_or("アプリ".to_owned(), |a| a.name.clone());
            self.families.push(RestoreFamily {
                key: u.key.clone(),
                endpoint: u.endpoint.clone(),
                identifier: u.identifier.clone(),
                generation: self.generation,
                name,
                roots,
                initial: frame.sessions.iter().map(|c| c.token.clone()).collect(),
                blocked: if conflict {
                    "initial ownership ambiguous".to_owned()
                } else {
                    String::new()
                },
                released: false,
                departed: false,
                fulfilled: false,
                claimed: BTreeSet::new(),
                excluded: HashSet::new(),
            });
        }
        self.reconcile(&frame);
        self.update_note();
        self.info(format!(
            "solo start: generation={} app={} owned={} families={} ok={ok}",
            self.generation,
            app_name(&req.key),
            self.undo.len(),
            self.families.len()
        ));
        Ok(ok)
    }

    /// 命令を実行する。`Ok(false)` は「全部は書けなかった」(一部は書けているかもしれない)。
    pub fn execute(&mut self, req: &AudioRequest) -> Result<bool, ExecError> {
        if matches!(req.op, Op::Unsolo | Op::Shutdown) {
            return self.restore().map_err(ExecError::Unknown);
        }
        if let Op::TabReady(generation) = req.op {
            // 古い世代の「戻し終えた」で、今の守りを外さない。準備中の取消では、まだ守っていないこともある。
            if generation != self.generation
                || self
                    .tab_guard
                    .get(&req.key)
                    .is_some_and(|g| *g != generation)
            {
                return Err(ExecError::Rejected(ERR_TAB_GENERATION.to_owned()));
            }
            self.tab_guard.remove(&req.key);
            return Ok(true);
        }
        // 書く前の取得で古い予定が働かないよう、手で押した意図を先に優先する(段階2d で出力先の戻りも)。
        if matches!(req.op, Op::Mute(_) | Op::Solo) {
            self.return_note.clear();
            // M はその行、ソロは要求の対象の行全部: 戻ったときの予定より、いま押した意図を優先する。
            let keys: HashSet<&str> = if req.op == Op::Solo {
                req.targets.iter().map(|(_, k)| k.as_str()).collect()
            } else {
                HashSet::from([req.key.as_str()])
            };
            self.return_checks
                .retain(|(_, key, _), _| !keys.contains(key.as_str()));
        }
        let frame = self.capture().map_err(ExecError::Unknown)?;
        if let Op::TabMute { generation, muted } = req.op {
            if generation != self.generation || self.solo_key.is_none() {
                return Err(ExecError::Rejected(ERR_TAB_GENERATION.to_owned()));
            }
            // 黙らせ直す前にブラウザのセッションが消えていた(終了・再起動): 確かめられたら、拡張の戻しへ進んでよい。
            if muted
                && self.tab_guard.get(&req.key) == Some(&generation)
                && frame.complete
                && frame.endpoint == req.endpoint
            {
                let owned: Vec<String> = self
                    .undo
                    .iter()
                    .filter(|(_, u)| u.key == req.key)
                    .map(|(t, _)| t.clone())
                    .collect();
                if !owned.is_empty() && !frame.sessions.iter().any(|s| s.key == req.key) {
                    let mut all_gone = true;
                    for t in &owned {
                        all_gone &= matches!(self.backend.session_value(t), Ok(None));
                    }
                    if all_gone {
                        return Ok(true);
                    }
                }
            }
        }
        Self::check(req, &frame)?;
        if req.op == Op::Solo {
            let selected = frame.apps.iter().find(|a| a.key == req.key);
            if selected.is_none_or(|a| a.is_system) {
                return Err(ExecError::Rejected(ERR_NOT_SOLO.to_owned()));
            }
            return self.solo(req);
        }
        if let Op::Device(id) = &req.op {
            let result = self.backend.set_default_device(id);
            // 手確認で追えるように、切り替えの結果とソロの有無を残す(12/06 の手確認で、ログから追えなかった)。
            let outcome = match &result {
                Ok(true) => "ok",
                Ok(false) => "refused",
                Err(_) => "unknown",
            };
            self.info(format!(
                "device switch: result={outcome} solo={}",
                self.solo_key.is_some()
            ));
            return result.map_err(ExecError::Unknown);
        }
        if req.key == MASTER_KEY {
            let write = match req.op {
                Op::Volume(v) => MasterWrite::Volume(v),
                Op::Mute(m) => MasterWrite::Mute(m),
                _ => return Err(ExecError::Rejected("対応していない音声操作です".to_owned())),
            };
            return self
                .backend
                .set_master(&req.endpoint, write)
                .map_err(ExecError::Unknown);
        }
        if matches!(req.op, Op::Mute(_)) {
            // 手で M を押した: そのアプリの引継ぎは止める(押した値が使う人の意図)。音量では止めない。
            for fi in 0..self.families.len() {
                if self.families[fi].key == req.key {
                    self.block(fi, "manual mute intent");
                }
            }
        }
        let tokens: Vec<String> = frame
            .sessions
            .iter()
            .filter(|s| s.key == req.key)
            .map(|s| s.token.clone())
            .collect();
        let mut ok = true;
        if let Op::TabMute { .. } = req.op {
            // ソロで黙らせた(この世代の所有記録がある)セッションだけ。無ければ断る(戻せなくなるので書かない)。
            if tokens.iter().any(|t| {
                self.undo
                    .get(t)
                    .is_none_or(|u| u.generation != self.generation)
            }) {
                return Err(ExecError::Rejected(ERR_TAB_OWNERSHIP.to_owned()));
            }
            self.tab_guard.insert(req.key.clone(), self.generation);
        }
        for token in tokens {
            // 1つ失敗しても残りは書く(Python 版と同じ)。結果は「全部できたか」。
            let done = match req.op {
                Op::Volume(v) => self.backend.set_session_volume(&token, v),
                Op::Mute(m) => {
                    let done = self.set_mute(&token, m);
                    if matches!(done, Ok(true)) {
                        // 手で M を押した: その値が使う人の意図。ソロの解除で戻さない。
                        self.undo.remove(&token);
                    }
                    done
                }
                Op::TabMute { muted, .. } => {
                    // 書いている間は「確かめていない」。黙らせ直せたと読めたときだけ、また確かめた記録にする。
                    if let Some(u) = self.undo.get_mut(&token) {
                        u.confirmed = false;
                    }
                    let done = self.set_mute(&token, muted);
                    if muted
                        && matches!(done, Ok(true))
                        && let Some(u) = self.undo.get_mut(&token)
                    {
                        u.confirmed = true;
                    }
                    done
                }
                _ => return Err(ExecError::Rejected("対応していない音声操作です".to_owned())),
            };
            ok = matches!(done, Ok(true)) && ok;
        }
        if ok && matches!(req.op, Op::Mute(_)) {
            self.families.retain(|f| f.key != req.key);
        }
        if ok && let Op::TabMute { muted, .. } = req.op {
            if muted {
                self.tab_unmuted.remove(&req.key); // 黙らせ直した
            } else {
                self.tab_unmuted.insert(req.key.clone(), self.generation);
            }
        }
        Ok(ok)
    }

    /// Backend を捨てる。
    pub fn close(mut self) -> Result<(), String> {
        self.backend.close()
    }
}

/// ワーカーから GUI への知らせ。
#[derive(Debug, Clone, PartialEq)]
enum Packet {
    // 大きいので箱に入れる(ほかの種類まで同じ大きさにならないように)。
    Result(Box<ResultPacket>),
    /// Backend を作れなかった。一度も何もしていなければ、終わってよい。
    StartupError {
        safe_to_exit: bool,
    },
    /// 終了の後始末が済んだ。
    Stopped,
}

#[derive(Debug, Clone, PartialEq)]
struct ResultPacket {
    id: u64,
    ok: bool,
    error: Option<String>,
    frame: Option<AudioFrame>,
    devices: Option<Vec<Device>>,
    peaks: Option<(HashMap<String, f32>, f32)>,
    superseded: bool,
    unavailable: bool,
    /// 実行した後のソロの状態(段階2b)。毎回載せる(GUI はこれで「ソロ中か」を知る)。
    solo: Option<SoloState>,
    /// ワーカーが書いたログ(GUI の側でファイルへ書く)。
    log: Vec<String>,
    /// 終わるときの警告(終了の結果だけ。段階2f)。
    shutdown_warning: String,
}

/// GUI へ渡すソロの状態(Python 版の packet の solo_key・solo_endpoint・solo_generation・restore_note)。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SoloState {
    pub key: Option<String>,
    /// ソロを始めた出力先(ソロ中でなければ空)。
    pub endpoint: String,
    pub generation: u64,
    pub restore_note: String,
    /// 背景で取り直すべきか(ソロ中・引継ぎの予定がある間。段階2c)。
    pub monitoring: bool,
}

impl SoloState {
    fn of(engine: &AudioEngine) -> Self {
        SoloState {
            key: engine.solo_key.clone(),
            endpoint: if engine.solo_key.is_some() {
                engine.solo_endpoint.clone()
            } else {
                String::new()
            },
            generation: engine.generation,
            restore_note: engine.restore_note.clone(),
            monitoring: engine.monitoring(),
        }
    }
}

impl ResultPacket {
    fn new(id: u64) -> Self {
        ResultPacket {
            id,
            ok: false,
            error: None,
            frame: None,
            devices: None,
            peaks: None,
            superseded: false,
            unavailable: false,
            solo: None,
            log: Vec::new(),
            shutdown_warning: String::new(),
        }
    }
}

/// GUI とワーカーが一緒に持つもの。
struct Shared {
    commands: Mutex<VecDeque<AudioRequest>>,
    wake: Condvar,
    results: Mutex<VecDeque<Packet>>,
    /// 結果を積んだあとに呼ぶ。本番は制御用の窓へ `PostMessageW`(結果そのものは載せない)。
    notify: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn send(&self, packet: Packet) {
        lock(&self.results).push_back(packet);
        (self.notify)();
    }
}

/// Mutex を借りる。相手のスレッドが借りたまま落ちても(毒入り)、中身はそのまま使う。
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn run_worker(shared: Arc<Shared>, factory: Factory) {
    let backend = match factory() {
        Ok(b) => b,
        Err(_) => {
            shared.send(Packet::StartupError { safe_to_exit: true });
            return;
        }
    };
    let mut engine = AudioEngine::new(backend);
    // ループは終了の要求が成功したときだけ抜け、その結果を値として返す。
    let mut p = loop {
        let req = {
            let mut queue = lock(&shared.commands);
            loop {
                if let Some(req) = queue.pop_front() {
                    break req;
                }
                queue = shared.wake.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        let mut p = ResultPacket::new(req.id);
        let mut stop = false;
        if Instant::now() > req.deadline {
            p.error = Some(ERR_EXPIRED.to_owned());
        } else {
            match req.op {
                Op::Poll(PollKind::State) => match engine.capture() {
                    Ok(f) => (p.frame, p.ok) = (Some(f), true),
                    Err(_) => p.error = Some(ERR_UNKNOWN.to_owned()),
                },
                Op::Poll(PollKind::Devices) => match engine.backend.read_devices() {
                    Ok(d) => (p.devices, p.ok) = (Some(d), true),
                    Err(_) => p.error = Some(ERR_UNKNOWN.to_owned()),
                },
                Op::Poll(PollKind::Peaks) => match engine.backend.peaks() {
                    Ok(v) => (p.peaks, p.ok) = (Some(v), true),
                    Err(_) => p.error = Some(ERR_UNKNOWN.to_owned()),
                },
                Op::Volume(_)
                | Op::Mute(_)
                | Op::Device(_)
                | Op::Solo
                | Op::Unsolo
                | Op::TabMute { .. }
                | Op::TabReady(_)
                | Op::Shutdown => {
                    match engine.execute(&req) {
                        Ok(ok) => {
                            p.ok = ok;
                            if !ok {
                                p.error = Some(ERR_INCOMPLETE.to_owned());
                            }
                            // 書いたあとに読み直した値を渡す。読み直せなければ成功にしない。
                            if req.op != Op::Shutdown || !ok {
                                match engine.capture() {
                                    Ok(f) => p.frame = Some(f),
                                    Err(_) => {
                                        p.ok = false;
                                        p.error = Some(ERR_UNKNOWN.to_owned());
                                    }
                                }
                            }
                            // 切り替えたら「いまの出力先」の印も読み直す(Python 版と同じく、読めなければ失敗)。
                            if matches!(req.op, Op::Device(_)) && p.frame.is_some() {
                                match engine.backend.read_devices() {
                                    Ok(d) => p.devices = Some(d),
                                    Err(_) => {
                                        p.ok = false;
                                        p.error = Some(ERR_UNKNOWN.to_owned());
                                    }
                                }
                            }
                            stop = req.op == Op::Shutdown && p.ok;
                        }
                        Err(ExecError::Rejected(msg)) => p.error = Some(msg),
                        Err(ExecError::Unknown(_)) => p.error = Some(ERR_UNKNOWN.to_owned()),
                    }
                }
            }
        }
        p.solo = Some(SoloState::of(&engine));
        p.log = engine.take_log();
        if stop {
            // 終わるときの警告(戻せないかもしれないアプリ。段階2f)を、終了の結果と一緒に渡す
            p.shutdown_warning = engine.shutdown_warning();
            break p;
        }
        shared.send(Packet::Result(Box::new(p)));
    };
    // 後始末が済むまで、終了の結果は送らない(GUI は「確認中」のまま待つ)。
    let cleaned = engine.close().is_ok();
    if !cleaned {
        p.ok = false;
        p.unavailable = true;
        p.error = Some(ERR_CLEANUP.to_owned());
    }
    shared.send(Packet::Result(Box::new(p)));
    if cleaned {
        shared.send(Packet::Stopped);
    }
}

/// 命令の結果の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandStatus {
    Done,
    Failed,
    /// 期限を過ぎた。取り消してはいない。結果が届いたら Done / Failed がもう一度来る。
    Pending,
    /// 後から来た同じ行の音量にまとめられた。
    Superseded,
}

/// GUI が受け取る出来事(Python 版の Signal の代わり)。
#[derive(Debug, Clone, PartialEq)]
pub enum AudioEvent {
    Command {
        id: u64,
        status: CommandStatus,
        error: String,
    },
    /// 行・出力先・エラーの表示が変わった。
    Changed,
    /// メーターの値だけが変わった。
    MetersChanged,
    /// 終了の後始末の結果。true なら常駐を終えてよい。
    ShutdownFinished(bool),
    /// 終了の後始末が期限を過ぎた(まだ待つ)。
    ShutdownPending,
    /// ワーカーが書いたログの1行(ソロの開始・戻しの結果など。GUI がファイルへ書く)。
    Log(String),
    /// 終わるときの警告(戻せないかもしれないアプリ)。終了の結果の直前に届く(段階2f)。
    ShutdownWarning(String),
}

/// GUI の側の窓口。GUI のスレッドだけが持つ。読み取りは手元の写しを返すだけで、ワーカーを待たない。
pub struct AudioService {
    shared: Arc<Shared>,
    factory: Option<Factory>,
    thread: Option<JoinHandle<()>>,
    timeout: Duration,
    last_id: u64,
    pending: HashMap<u64, AudioRequest>,
    late: HashSet<u64>,
    polls: HashSet<PollKind>,
    /// 取得の途中で「今より後の取得」を頼まれた種類。いまの取得が終わったら、もう1回取る(段階2a)。
    repoll: HashSet<PollKind>,
    accepting: bool,
    unavailable: bool,
    safe_to_exit: bool,
    shutdown_id: Option<u64>,
    frame: AudioFrame,
    devices: Vec<Device>,
    peaks: HashMap<String, f32>,
    master_peak: f32,
    /// 種類ごとの最後のエラー(先に起きたものを表示する)。
    errors: Vec<(&'static str, String)>,
    error: String,
    ready: bool,
    /// 最後に反映した frame を取った要求の番号。
    frame_request: u64,
    /// 最後に届いたソロの状態(段階2b)。
    solo: SoloState,
    /// 次に背景で取り直す時刻(`monitoring` の間だけ)。
    next_background: Option<Instant>,
    outbox: Vec<AudioEvent>,
}

impl AudioService {
    /// `notify` はワーカーのスレッドから呼ばれる。中で GUI を触らず、合図を送るだけにすること。
    pub fn new(
        factory: Factory,
        timeout: Duration,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        AudioService {
            shared: Arc::new(Shared {
                commands: Mutex::new(VecDeque::new()),
                wake: Condvar::new(),
                results: Mutex::new(VecDeque::new()),
                notify: Box::new(notify),
            }),
            factory: Some(factory),
            thread: None,
            timeout,
            last_id: 0,
            pending: HashMap::new(),
            late: HashSet::new(),
            polls: HashSet::new(),
            repoll: HashSet::new(),
            accepting: true,
            unavailable: false,
            safe_to_exit: false,
            shutdown_id: None,
            frame: AudioFrame::default(),
            devices: Vec::new(),
            peaks: HashMap::new(),
            master_peak: 0.0,
            errors: Vec::new(),
            error: String::new(),
            ready: false,
            frame_request: 0,
            solo: SoloState::default(),
            next_background: None,
            outbox: Vec::new(),
        }
    }

    /// ワーカーのスレッドを始め、最初の取得を頼む。
    pub fn start(&mut self) -> std::io::Result<()> {
        let Some(factory) = self.factory.take() else {
            return Ok(());
        };
        let shared = Arc::clone(&self.shared);
        let handle = std::thread::Builder::new()
            .name("otosata-audio".to_owned())
            .spawn(move || run_worker(shared, factory))?;
        self.thread = Some(handle);
        self.poll(PollKind::State);
        self.poll(PollKind::Devices);
        Ok(())
    }

    pub fn apps(&self) -> &[AppInfo] {
        &self.frame.apps
    }

    pub fn frame(&self) -> &AudioFrame {
        &self.frame
    }

    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    /// 既定の出力機器の全体の音量。出力機器が無ければ None。
    pub fn master(&self) -> Option<&Master> {
        self.frame.master.as_ref()
    }

    pub fn peaks(&self) -> (&HashMap<String, f32>, f32) {
        (&self.peaks, self.master_peak)
    }

    pub fn error(&self) -> &str {
        &self.error
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn is_unavailable(&self) -> bool {
        self.unavailable
    }

    pub fn frame_request(&self) -> u64 {
        self.frame_request
    }

    /// ソロ中の行の key(戻しきるまで残る)。
    pub fn solo_key(&self) -> Option<&str> {
        self.solo.key.as_deref()
    }

    /// ソロの状態(始めた出力先・世代・戻す途中の知らせ)。
    pub fn solo(&self) -> &SoloState {
        &self.solo
    }

    /// ワーカーのスレッドが終わったか(後始末が済んだか)。
    pub fn worker_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    fn enqueue(&mut self, req: AudioRequest) {
        let id = req.id;
        self.pending.insert(id, req.clone());
        let mut superseded = None;
        let overflow = {
            let mut queue = lock(&self.shared.commands);
            if queue.len() >= QUEUE_LIMIT {
                true
            } else {
                // 末尾が同じ行・同じ書き込む先への未実行の音量なら、新しいほうにまとめる。
                // 末尾しか見ないので、間にミュートがあれば追い越さない。
                if let (Op::Volume(_), Some(old)) = (&req.op, queue.back())
                    && matches!(old.op, Op::Volume(_))
                    && (&old.key, &old.endpoint, &old.targets)
                        == (&req.key, &req.endpoint, &req.targets)
                {
                    superseded = queue.pop_back().map(|old| old.id);
                }
                queue.push_back(req);
                self.shared.wake.notify_one();
                false
            }
        };
        if let Some(old) = superseded {
            self.pending.remove(&old);
            self.outbox.push(AudioEvent::Command {
                id: old,
                status: CommandStatus::Superseded,
                error: String::new(),
            });
        }
        if overflow {
            // 失敗は、ワーカーの結果と同じ道で次の pump() に届ける。ここで直接 deliver すると、
            // 呼び出し元(shutdown など)がこのあと状態を書き換える前に結果が反映され、順番が逆になる
            // (12/05 に見つけた: 満杯のときの終了で shutdown_id が残り、二度と頼み直せなくなっていた)。
            // Python 版も QTimer.singleShot(0) で後から届けている。
            let mut p = ResultPacket::new(id);
            p.error = Some(ERR_BUSY.to_owned());
            self.shared.send(Packet::Result(Box::new(p)));
        }
    }

    /// 取得を頼む。同じ種類がまだ終わっていなければ重ねない。
    pub fn poll(&mut self, kind: PollKind) {
        if self.unavailable || !self.accepting || self.polls.contains(&kind) {
            return;
        }
        self.polls.insert(kind);
        let id = self.new_id();
        let deadline = Instant::now() + self.timeout;
        self.enqueue(AudioRequest {
            id,
            op: Op::Poll(kind),
            key: String::new(),
            endpoint: String::new(),
            targets: Vec::new(),
            deadline,
        });
    }

    /// 背景の取り直し(Python 版の 1 秒ごとの `_background` タイマー)。ソロ中・引継ぎの予定がある間だけ、
    /// ペインを閉じていても状態を取り直す(再起動したアプリが現れたら、開かなくてもミュートを戻すため)。
    /// GUI の 50ms のタイマーから呼ぶ。
    pub fn tick_background(&mut self, now: Instant) {
        if !self.solo.monitoring {
            self.next_background = None;
            return;
        }
        match self.next_background {
            Some(t) if now < t => {}
            Some(_) => {
                self.poll(PollKind::State);
                self.next_background = Some(now + BACKGROUND_POLL);
            }
            None => self.next_background = Some(now + BACKGROUND_POLL),
        }
    }

    /// 今より後に始まる取得を1回は確かにし、境の番号を返す。`frame_request()` がこれより大きければ、
    /// その値は今より後に取ったもの(Python 版の `poll_after_now`)。
    /// 同じ種類の取得が走っていると `poll` は重ねないが、走っている取得は今より前の値を返しうる
    /// (11/21 査読 R3)。そのときは、終わったあとにもう1回取る。
    pub fn poll_after_now(&mut self, kind: PollKind) -> u64 {
        let threshold = self.last_id;
        if self.polls.contains(&kind) {
            self.repoll.insert(kind);
        } else {
            self.poll(kind);
        }
        threshold
    }

    /// 行への命令を積み、要求 ID を返す。結果は `pump()` の `AudioEvent::Command` で届く。
    pub fn request(&mut self, op: Op, key: &str) -> u64 {
        let id = self.new_id();
        if self.unavailable || !self.accepting {
            let error = if self.unavailable {
                ERR_UNAVAILABLE
            } else {
                ERR_SHUTTING_DOWN
            };
            self.outbox.push(AudioEvent::Command {
                id,
                status: CommandStatus::Failed,
                error: error.to_owned(),
            });
            return id;
        }
        let req = AudioRequest {
            id,
            op,
            key: key.to_owned(),
            endpoint: self.frame.endpoint.clone(),
            targets: self
                .frame
                .sessions
                .iter()
                .map(|s| (s.token.clone(), s.key.clone()))
                .collect(),
            deadline: Instant::now() + self.timeout,
        };
        self.enqueue(req);
        id
    }

    /// 終了の後始末を頼む。結果は `AudioEvent::ShutdownFinished`。
    pub fn shutdown(&mut self) {
        if self.unavailable {
            self.outbox
                .push(AudioEvent::ShutdownFinished(self.safe_to_exit));
            return;
        }
        if self.shutdown_id.is_none() {
            self.shutdown_id = Some(self.request(Op::Shutdown, ""));
            self.accepting = false;
        }
    }

    /// 届いた結果を受け取り、期限を確かめて、溜まった出来事を返す。合図のたびと、50ms ごとに呼ぶ。
    pub fn pump(&mut self) -> Vec<AudioEvent> {
        let packets: Vec<Packet> = lock(&self.shared.results).drain(..).collect();
        for p in packets {
            self.deliver(p);
        }
        self.check_deadlines(Instant::now());
        std::mem::take(&mut self.outbox)
    }

    fn check_deadlines(&mut self, now: Instant) {
        let mut late: Vec<(u64, bool, bool)> = self
            .pending
            .values()
            .filter(|r| now > r.deadline && !self.late.contains(&r.id))
            .map(|r| (r.id, r.op.is_poll(), r.op == Op::Shutdown))
            .collect();
        late.sort_by_key(|(id, _, _)| *id);
        for (id, is_poll, is_shutdown) in late {
            self.late.insert(id);
            self.error = ERR_LATE.to_owned();
            self.outbox.push(AudioEvent::Changed);
            if !is_poll {
                self.outbox.push(AudioEvent::Command {
                    id,
                    status: CommandStatus::Pending,
                    error: ERR_LATE.to_owned(),
                });
            }
            if is_shutdown {
                self.outbox.push(AudioEvent::ShutdownPending);
            }
        }
    }

    fn deliver(&mut self, packet: Packet) {
        let p = match packet {
            Packet::Stopped => {
                self.outbox.push(AudioEvent::ShutdownFinished(true));
                return;
            }
            Packet::StartupError { safe_to_exit } => {
                self.unavailable = true;
                self.safe_to_exit = safe_to_exit;
                self.error = ERR_UNAVAILABLE.to_owned();
                let mut failed: Vec<u64> = self
                    .pending
                    .values()
                    .filter(|r| !r.op.is_poll())
                    .map(|r| r.id)
                    .collect();
                failed.sort();
                for id in failed {
                    self.outbox.push(AudioEvent::Command {
                        id,
                        status: CommandStatus::Failed,
                        error: ERR_UNAVAILABLE.to_owned(),
                    });
                }
                self.pending.clear();
                self.polls.clear();
                self.repoll.clear();
                self.late.clear();
                if self.shutdown_id.is_some() {
                    self.outbox
                        .push(AudioEvent::ShutdownFinished(self.safe_to_exit));
                }
                self.outbox.push(AudioEvent::Changed);
                return;
            }
            Packet::Result(p) => *p,
        };
        let Some(req) = self.pending.remove(&p.id) else {
            return;
        };
        self.late.remove(&req.id);
        if let Op::Poll(kind) = req.op {
            self.polls.remove(&kind);
            if self.repoll.remove(&kind) {
                self.poll(kind);
            }
        }
        if p.unavailable {
            self.unavailable = true;
        }
        for line in p.log {
            self.outbox.push(AudioEvent::Log(line));
        }
        if !p.shutdown_warning.is_empty() {
            self.outbox
                .push(AudioEvent::ShutdownWarning(p.shutdown_warning.clone()));
        }
        if let Some(solo) = p.solo {
            if solo.monitoring != self.solo.monitoring {
                let state = if solo.monitoring { "on" } else { "off" };
                self.outbox
                    .push(AudioEvent::Log(format!("audio background poll: {state}")));
            }
            self.solo = solo;
        }
        if p.superseded {
            self.outbox.push(AudioEvent::Command {
                id: req.id,
                status: CommandStatus::Superseded,
                error: String::new(),
            });
            return;
        }
        if let Some(frame) = p.frame {
            let endpoint_changed = self.frame.endpoint != frame.endpoint;
            self.frame = frame;
            self.ready = true;
            self.frame_request = req.id;
            if endpoint_changed {
                self.peaks.clear();
                self.master_peak = 0.0;
                self.poll(PollKind::Devices);
            }
        }
        if let Some(devices) = p.devices {
            self.devices = devices;
        }
        if let Some((peaks, master)) = p.peaks {
            self.peaks = peaks;
            self.master_peak = master;
        }
        // 種類ごとのエラーを覚える。並びは Python 版の dict と同じ: 上書きは元の位置のまま、新しい種類は末尾。
        let label = req.op.label();
        match (self.errors.iter_mut().find(|(l, _)| *l == label), &p.error) {
            (Some(slot), Some(e)) => slot.1 = e.clone(),
            (None, Some(e)) => self.errors.push((label, e.clone())),
            (_, None) => self.errors.retain(|(l, _)| *l != label),
        }
        self.error = self
            .errors
            .first()
            .map(|(_, e)| e.clone())
            .unwrap_or_default();
        if !self.late.is_empty() && self.error.is_empty() {
            self.error = ERR_LATE.to_owned();
        }
        if req.op == Op::Poll(PollKind::Peaks) {
            self.outbox.push(AudioEvent::MetersChanged);
            if !self.error.is_empty() {
                self.outbox.push(AudioEvent::Changed);
            }
        } else {
            self.outbox.push(AudioEvent::Changed);
        }
        if !req.op.is_poll() {
            self.outbox.push(AudioEvent::Command {
                id: req.id,
                status: if p.ok {
                    CommandStatus::Done
                } else {
                    CommandStatus::Failed
                },
                error: p.error.clone().unwrap_or_default(),
            });
        }
        if req.op == Op::Shutdown && !p.ok {
            self.accepting = true;
            self.shutdown_id = None;
            self.outbox.push(AudioEvent::ShutdownFinished(false));
        }
    }
}

#[cfg(test)]
mod tests;
