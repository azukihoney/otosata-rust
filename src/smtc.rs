//! ブラウザ以外のアプリの再生位置・再生/一時停止・シーク(段階1e-2。SMTC: GlobalSystemMediaTransportControls)。
//! Python 版 `app/otosata/smtc.py` の移植。SPEC §4・§7 1e。
//!
//! - WinRT には触らない部分(読んだ値の計算・行との結び付け・命令の前の確かめ・ワーカーのスレッド)をここに置く。
//!   WinRT を呼ぶところは `smtc_winrt.rs`(`SmtcManager`・`SmtcSession` の本物)。テストは偽物を使う。
//! - SMTC はワーカーのスレッドで読む。WinRT の呼び出しには全部期限を付け、GUI のスレッドでは待たない(SPEC §1)。
//! - ペインを開いている間だけ、1秒ごとに読む。開いた瞬間と、命令の結果のあとにもすぐ読む。
//! - アプリの行との結び付け(`match_media`)は確実なときだけ: SMTC の出所の名前(AppUserModelId)が、その行の
//!   exe の名前か Store アプリの ID と同じで、しかも相手が1対1に決まるとき。
//!   mpv を2つ開くと同じ「mpv.exe」が2つ出る(Python 版 11/19 PC-A で実測) → どちらとも結び付けない。
//! - 命令は、送る直前にもう一度「その名前の SMTC が1つだけか」「再生しているものが変わっていないか」を確かめる。

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::bridge::MediaLength;

/// ペインを開いている間、読み直す間隔。
pub const POLL: Duration = Duration::from_secs(1);
/// WinRT の呼び出し1つの期限。
pub const CALL_TIMEOUT: Duration = Duration::from_secs(2);
/// 曲名の取得の期限(遅いアプリがある)。
pub const PROPS_TIMEOUT: Duration = Duration::from_secs(1);
/// WinRT の時間は 100ns 単位。
pub const TICKS_PER_S: i64 = 10_000_000;
/// `PlaybackStatus` の「再生中」(試作3で実測: 4 = 再生中、5 = 一時停止)。
pub const STATUS_PLAYING: i32 = 4;
/// SMTC の命令の番号は、拡張の命令の番号(1から)と重ならないところから。
pub const FIRST_ID: u64 = 1_000_001;
/// 2001-01-01 00:00 UTC(WinRT の DateTime = 1601 年からの 100ns)。これより前の「更新時刻」は信じない
/// (Python 版の `upd.year > 2000`。アプリによっては 1601 年のまま送ってくる)。
const YEAR_2001: i64 = 126_227_808_000_000_000;
/// 1970-01-01 00:00 UTC を WinRT の DateTime で。
const UNIX_EPOCH: i64 = 116_444_736_000_000_000;

/// 1回読んだ再生の状態(GUI へはこれだけを渡す。WinRT のものは渡さない)。
#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    /// 出所の名前(AppUserModelId。普通のアプリは `mpv.exe` など)。
    pub aumid: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// 読んだ時点の再生位置(秒、最初からの)。
    pub position: f64,
    /// 長さ。分からなければ Unknown(SMTC にライブの区別は無い)。
    pub duration: MediaLength,
    pub seekable: bool,
    pub can_play: bool,
    pub can_pause: bool,
    /// 再生しているものの識別子(曲・動画が変わったら変わる)。長さは使わない
    /// (シークのたびに長さが変わる流れがあった。Python 版 11/19 試験用の音で実測)。
    pub track: (String, String),
}

/// WinRT から読んだ、そのままの値(時間は 100ns 単位の整数、時刻は 1601 年からの 100ns)。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timeline {
    pub status: i32,
    /// 再生の速さ(読めなければ None = 1倍)。
    pub rate: Option<f64>,
    pub start: i64,
    pub end: i64,
    pub position: i64,
    /// 位置を最後に更新した時刻。
    pub updated: i64,
    pub can_seek: bool,
    pub can_play: bool,
    pub can_pause: bool,
}

pub fn seconds(ticks: i64) -> f64 {
    ticks as f64 / TICKS_PER_S as f64
}

/// いまの時刻(WinRT の DateTime の形)。
pub fn now_ticks() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    UNIX_EPOCH + (since.as_nanos() / 100) as i64
}

/// 読んだ値から MediaInfo を作る(Python 版の `read_session`)。
pub fn read_session(aumid: &str, t: &Timeline, title: &str, artist: &str, now: i64) -> MediaInfo {
    let start = seconds(t.start);
    let end = seconds(t.end) - start;
    let mut pos = seconds(t.position) - start;
    let playing = t.status == STATUS_PLAYING;
    if playing && t.updated >= YEAR_2001 {
        // 位置は「最後に更新した時刻」時点の値。経過を足す(更新がまばらなアプリで止まって見えないように)。
        // 更新時刻が未来なら足さない(巻き戻さない)。
        let rate = t.rate.filter(|r| r.is_finite()).unwrap_or(1.0);
        pos += seconds(now - t.updated).max(0.0) * rate;
    }
    let duration = if end > 0.0 {
        pos = pos.min(end);
        MediaLength::Seconds(end)
    } else {
        MediaLength::Unknown
    };
    MediaInfo {
        aumid: aumid.to_owned(),
        title: title.to_owned(),
        artist: artist.to_owned(),
        playing,
        position: pos.max(0.0),
        duration,
        seekable: t.can_seek,
        can_play: t.can_play,
        can_pause: t.can_pause,
        track: (title.to_owned(), artist.to_owned()),
    }
}

/// アプリの行((key, その行の名前の集まり。小文字))と SMTC を、1対1に決まるものだけ結び付ける。
pub fn match_media(
    ids: &[(String, BTreeSet<String>)],
    media: &[MediaInfo],
) -> HashMap<String, MediaInfo> {
    // 出所の名前(小文字)ごとにまとめる。並びは最初に出た順。
    let mut by_aumid: Vec<(String, Vec<&MediaInfo>)> = Vec::new();
    for m in media {
        let a = m.aumid.to_lowercase();
        match by_aumid.iter_mut().find(|(k, _)| *k == a) {
            Some((_, list)) => list.push(m),
            None => by_aumid.push((a, vec![m])),
        }
    }
    let mut out: HashMap<String, MediaInfo> = HashMap::new();
    let mut claimed: HashMap<String, usize> = HashMap::new();
    for (aumid, ms) in &by_aumid {
        let keys: Vec<&String> = ids
            .iter()
            .filter(|(_, names)| names.contains(aumid))
            .map(|(k, _)| k)
            .collect();
        // 同じ名前の SMTC が複数・当てはまる行が複数 → 曖昧なので結ばない
        if ms.len() != 1 || keys.len() != 1 {
            continue;
        }
        out.insert(keys[0].clone(), ms[0].clone());
        *claimed.entry(keys[0].clone()).or_insert(0) += 1;
    }
    // 1つの行に別の名前の SMTC が2つ来ても曖昧
    out.retain(|k, _| claimed.get(k) == Some(&1));
    out
}

// ---------------------------------------------------------------- WinRT の窓口(本物は smtc_winrt.rs)

/// SMTC のセッション1つ。
pub trait SmtcSession {
    fn aumid(&self) -> String;
    fn timeline(&self) -> Result<Timeline, String>;
    /// 曲名とアーティスト(期限つき)。
    fn props(&self) -> Result<(String, String), String>;
    /// 再生(true)・一時停止(false)。受け付けられたか。
    fn play(&self, play: bool) -> Result<bool, String>;
    /// 再生位置を変える(100ns 単位、タイムラインの始まりから数えた絶対の値)。
    fn seek(&self, ticks: i64) -> Result<bool, String>;
}

/// セッションの一覧を返す窓口(WinRT の SessionManager)。
pub trait SmtcManager {
    fn sessions(&self) -> Result<Vec<Box<dyn SmtcSession>>, String>;
}

/// 窓口を作る(WinRT の `RequestAsync`。期限つき)。ワーカーのスレッドで呼ぶ。失敗したら、次に読むときに作り直す。
pub type ManagerFactory = Box<dyn FnMut() -> Result<Box<dyn SmtcManager>, String> + Send>;

/// 命令。
#[derive(Debug, Clone, PartialEq)]
pub enum SmtcOp {
    /// 再生(true)・一時停止(false)。
    Play(bool),
    /// 切り替え。向きは送る直前に読んだ本当の状態で決める。
    Toggle,
    /// 秒(絶対の位置)。
    Seek(f64),
}

/// 同期の処理の本体。ワーカーのスレッドからだけ使う(テストでは直接呼ぶ)。
pub struct SmtcEngine {
    factory: ManagerFactory,
    manager: Option<Box<dyn SmtcManager>>,
    /// 出所の名前 → 最後に読めた (曲名, アーティスト)。
    props: HashMap<String, (String, String)>,
}

impl SmtcEngine {
    pub fn new(factory: ManagerFactory) -> Self {
        SmtcEngine {
            factory,
            manager: None,
            props: HashMap::new(),
        }
    }

    /// 窓口(作れていれば使い回す)。
    fn manager(&mut self) -> Result<&dyn SmtcManager, String> {
        if self.manager.is_none() {
            self.manager = Some((self.factory)()?);
        }
        Ok(self.manager.as_deref().expect("just set"))
    }

    fn sessions(&mut self) -> Result<Vec<Box<dyn SmtcSession>>, String> {
        self.manager()?.sessions()
    }

    /// 曲名とアーティスト。期限に間に合わなかったら、直前に読めた値を使う(空にすると「再生しているものが
    /// 変わった」と見誤って、シークを取り消してしまうため)。
    fn props_of(&mut self, s: &dyn SmtcSession) -> (String, String) {
        let aumid = s.aumid().to_lowercase();
        match s.props() {
            Ok(got) => {
                self.props.insert(aumid, got.clone());
                got
            }
            Err(_) => self.props.get(&aumid).cloned().unwrap_or_default(),
        }
    }

    /// 全部読む。読めないセッションは飛ばす(一覧そのものが読めなければ Err)。
    pub fn read_all(&mut self, now: i64) -> Result<Vec<MediaInfo>, String> {
        let sessions = self.sessions()?;
        let mut out = Vec::new();
        for s in &sessions {
            let (title, artist) = self.props_of(s.as_ref());
            if let Ok(t) = s.timeline() {
                out.push(read_session(&s.aumid(), &t, &title, &artist, now));
            }
        }
        Ok(out)
    }

    /// 開いている間の1回ぶん(Python 版の `_main` の繰り返しの中身)。読めなかったら窓口を捨てて、空の一覧を返す
    /// (次の回で作り直す)。閉じていれば読まない(None)。
    pub fn poll_once(&mut self, active: bool, now: i64) -> Option<Vec<MediaInfo>> {
        if !active {
            return None;
        }
        match self.read_all(now) {
            Ok(media) => Some(media),
            Err(_) => {
                self.manager = None;
                Some(Vec::new())
            }
        }
    }

    /// 送る直前の確かめ: その名前の SMTC が1つだけで、再生しているものが変わっていないこと。
    fn target(
        &mut self,
        aumid: &str,
        track: &(String, String),
        now: i64,
    ) -> Result<(Box<dyn SmtcSession>, MediaInfo, Timeline), &'static str> {
        let want = aumid.to_lowercase();
        let mut found: Vec<Box<dyn SmtcSession>> = self
            .sessions()
            .map_err(|_| "gone")?
            .into_iter()
            .filter(|s| s.aumid().to_lowercase() == want)
            .collect();
        if found.is_empty() {
            return Err("gone");
        }
        if found.len() > 1 {
            return Err("ambiguous");
        }
        let s = found.remove(0);
        let (title, artist) = self.props_of(s.as_ref());
        let t = s.timeline().map_err(|_| "gone")?;
        let info = read_session(&s.aumid(), &t, &title, &artist, now);
        if &info.track != track {
            return Err("changed");
        }
        Ok((s, info, t))
    }

    /// 命令を実行する(Python 版の `_do_play`・`_do_toggle`・`_do_seek`)。結果は (受け付けられたか, 理由)。
    pub fn execute(
        &mut self,
        aumid: &str,
        op: &SmtcOp,
        track: &(String, String),
        now: i64,
    ) -> (bool, String) {
        let (s, info, t) = match self.target(aumid, track, now) {
            Ok(found) => found,
            Err(why) => return (false, why.to_owned()),
        };
        let done = match op {
            SmtcOp::Toggle | SmtcOp::Play(_) => {
                let play = match op {
                    SmtcOp::Play(p) => *p,
                    _ => !info.playing,
                };
                // アプリの能力の印(再生中は「再生」が下りている)で断られる命令は送らない。
                if (play && !info.can_play) || (!play && !info.can_pause) {
                    return (false, "refused".to_owned());
                }
                s.play(play)
            }
            SmtcOp::Seek(secs) => {
                if !info.seekable {
                    return (false, "not seekable".to_owned());
                }
                let mut secs = secs.max(0.0);
                if let MediaLength::Seconds(d) = info.duration {
                    secs = secs.min(d);
                }
                // タイムラインの始まりからの絶対の値で送る。
                let ticks = t.start + (secs * TICKS_PER_S as f64).round() as i64;
                s.seek(ticks)
            }
        };
        match done {
            Ok(true) => (true, String::new()),
            Ok(false) => (false, "refused".to_owned()),
            Err(e) if e == "timeout" => (false, "timeout".to_owned()),
            Err(_) => (false, "refused".to_owned()),
        }
    }
}

// ---------------------------------------------------------------- ワーカーのスレッドと GUI の窓口

/// GUI が受け取る出来事。
#[derive(Debug, Clone, PartialEq)]
pub enum SmtcEvent {
    /// 読んだ一覧(読めなかったら空)。
    Media(Vec<MediaInfo>),
    Result {
        id: u64,
        ok: bool,
        error: String,
    },
}

struct Command {
    id: u64,
    aumid: String,
    op: SmtcOp,
    track: (String, String),
}

#[derive(Default)]
struct Inbox {
    active: bool,
    /// すぐ読み直す(開いた瞬間・命令の結果のあと)。
    wake: bool,
    stop: bool,
    commands: VecDeque<Command>,
}

struct Shared {
    inbox: Mutex<Inbox>,
    cv: Condvar,
    out: Mutex<VecDeque<SmtcEvent>>,
    notify: Box<dyn Fn() + Send + Sync>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn send(&self, e: SmtcEvent) {
        lock(&self.out).push_back(e);
        (self.notify)();
    }
}

fn run(shared: Arc<Shared>, mut engine: SmtcEngine, poll: Duration) {
    let mut next_poll = Instant::now();
    loop {
        // 頼みごとを待つ(命令・すぐ読む・止まれ)。開いている間は、読み直す時刻まで。
        let (command, read) = {
            let mut inbox = lock(&shared.inbox);
            loop {
                if inbox.stop {
                    return;
                }
                if let Some(c) = inbox.commands.pop_front() {
                    break (Some(c), false);
                }
                let now = Instant::now();
                if inbox.active && (inbox.wake || now >= next_poll) {
                    inbox.wake = false;
                    break (None, true);
                }
                inbox = if inbox.active {
                    shared
                        .cv
                        .wait_timeout(inbox, next_poll.saturating_duration_since(now))
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                } else {
                    shared.cv.wait(inbox).unwrap_or_else(|e| e.into_inner())
                };
            }
        };
        if let Some(c) = command {
            let (ok, error) = engine.execute(&c.aumid, &c.op, &c.track, now_ticks());
            shared.send(SmtcEvent::Result {
                id: c.id,
                ok,
                error,
            });
            // 結果の位置・状態をすぐ読み直す。
            lock(&shared.inbox).wake = true;
            continue;
        }
        if read {
            next_poll = Instant::now() + poll;
            if let Some(media) = engine.poll_once(true, now_ticks()) {
                shared.send(SmtcEvent::Media(media));
            }
        }
    }
}

/// GUI の側の窓口。
pub struct SmtcService {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    last_id: u64,
    outbox: Vec<SmtcEvent>,
}

impl SmtcService {
    /// ワーカーのスレッドを始める。`make` はワーカーのスレッドの中で呼ばれ、窓口を作る関数を返す
    /// (WinRT の初期化もその中で)。`notify` はワーカーのスレッドから呼ばれる。
    pub fn start(
        make: impl FnOnce() -> ManagerFactory + Send + 'static,
        poll: Duration,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            inbox: Mutex::new(Inbox::default()),
            cv: Condvar::new(),
            out: Mutex::new(VecDeque::new()),
            notify: Box::new(notify),
        });
        let for_thread = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("otosata-smtc".to_owned())
            .spawn(move || run(for_thread, SmtcEngine::new(make()), poll))?;
        Ok(SmtcService {
            shared,
            thread: Some(thread),
            last_id: FIRST_ID - 1,
            outbox: Vec::new(),
        })
    }

    /// ペインを開いている間だけ読む。開いた瞬間にもすぐ読む。
    pub fn set_active(&mut self, active: bool) {
        let mut inbox = lock(&self.shared.inbox);
        inbox.active = active;
        if active {
            inbox.wake = true;
        }
        self.shared.cv.notify_all();
    }

    /// 命令を積み、番号を返す。結果は `pump()` の `SmtcEvent::Result` で届く。
    pub fn command(&mut self, aumid: &str, op: SmtcOp, track: &(String, String)) -> u64 {
        self.last_id += 1;
        let id = self.last_id;
        if self.thread.is_none() {
            self.outbox.push(SmtcEvent::Result {
                id,
                ok: false,
                error: "not started".to_owned(),
            });
            return id;
        }
        lock(&self.shared.inbox).commands.push_back(Command {
            id,
            aumid: aumid.to_owned(),
            op,
            track: track.clone(),
        });
        self.shared.cv.notify_all();
        id
    }

    pub fn pump(&mut self) -> Vec<SmtcEvent> {
        let mut events = std::mem::take(&mut self.outbox);
        events.extend(lock(&self.shared.out).drain(..));
        events
    }

    /// スレッドを止めて、終わるのを待つ(WinRT の呼び出しの途中なら、その期限まで)。
    pub fn stop(&mut self) {
        lock(&self.shared.inbox).stop = true;
        self.shared.cv.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for SmtcService {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests;
