//! Helium の拡張との通信(段階1c-1。SPEC §6)。Python 版 `app/otosata/bridge.py` の移植。
//!
//! - 待ち受けは 127.0.0.1 だけ。Origin が Otosata の拡張でない接続は、つなぐ前に 403 で断る。Host も確かめる。
//! - 受け取るメッセージは形と大きさを確かめる。形が違うものは捨てる(タブの一覧は、形の違う1件だけを捨てる)。
//! - 拡張からの接続は1本だけ。新しい接続が来たら古い方を閉じる。
//! - 命令には番号を付け、期限のうちに返事が無ければ失敗にする。切れている間の命令は溜めずに失敗にする。
//!
//! 作りは音声のワーカー(`audio_worker`)と同じ形:
//! - 通信のスレッドが、待ち受け・読み書きだけをする(WebSocket は tungstenite の同期版)。
//!   受け取ったものは形を確かめてから箱に積み、`notify`(本番は制御用の窓への `PostMessageW`)で知らせる。
//! - GUI の側の窓口(`BridgeService`)は、命令の番号と期限を持ち、`pump()` で出来事を受け取る。
//!   通信のスレッドを待たない。

use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

pub const PORT: u16 = 47613;
/// extension/manifest.json の `key` から決まる拡張の ID。
pub const EXTENSION_ID: &str = "fjpiochkcnanaonffipoehkjikkfkpho";
pub const ALLOWED_ORIGIN: &str = "chrome-extension://fjpiochkcnanaonffipoehkjikkfkpho";
/// 通信の版(拡張の sw.js の PROTO と同じ)。
pub const PROTO: i64 = 5;
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
/// 再生・一時停止は凍結タブを起こすので長めに(拡張の起こす待ち 2秒+ページ 1.5秒)。
pub const PLAY_TIMEOUT: Duration = Duration::from_secs(5);
/// タブのソロは、ほかのタブを全部ミュートするので長めに(Python 版と同じ 10秒)。
pub const SOLO_TIMEOUT: Duration = Duration::from_secs(10);
/// ファビコンの data URL を含むので少し大きめ。
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;
pub const MAX_TABS: usize = 500;
pub const MAX_FAVICON: usize = 64 * 1024;
/// 再生位置・長さとして受け取る上限(秒)。
pub const MAX_SECONDS: f64 = 7.0 * 24.0 * 3600.0;
/// 拡張の版が違うときの知らせ(タブのソロだけを止める)。
pub const ERR_PROTO: &str = "拡張の版が違います。読み込み直してください";

/// 通信のスレッドが1回に待つ長さ。命令を送るまでの遅れの上限にもなる。
const POLL: Duration = Duration::from_millis(20);
/// つなぐときのやりとり(HTTP の Upgrade)を待つ長さ。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

// ---------------------------------------------------------------- 受け取る形

/// 要素の長さ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaLength {
    Seconds(f64),
    /// 長さが無限(ライブ配信)。
    Live,
    /// 読み込み中・不明。
    Unknown,
}

/// タブの中の、操作の対象の要素。
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub frame_id: i64,
    /// 要素の世代(ページ・フレームが変わると変わる)。命令はこれを確かめてから実行される。
    pub gen_id: String,
    pub eid: i64,
    pub volume: f64,
    pub muted: bool,
    pub paused: bool,
    pub current_time: f64,
    pub duration: MediaLength,
    pub seekable: bool,
    /// None: 古い拡張(paused に従う従来の時刻の補間)。
    pub advancing: Option<bool>,
}

/// `--debug-tab-time` の標本の識別子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Diag {
    pub snapshot_seq: i64,
    pub sample_seq: i64,
    pub sample_at: i64,
    pub sent_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabInfo {
    pub id: i64,
    pub window_id: i64,
    pub index: i64,
    pub title: String,
    /// data URL か空。
    pub favicon: String,
    pub audible: bool,
    pub muted: bool,
    pub discarded: bool,
    pub frozen: bool,
    pub target: Option<Target>,
    /// Otosata が「自動で捨てない」を付けている。
    pub kept: bool,
    pub diag: Option<Diag>,
}

// Python 版の _int・_bool・_num01・_seconds・_duration。JSON の true/false は数として受けない
// (Python は bool が int の仲間なので、わざわざ断っていた。serde_json では別の種類なので自然に断れる)。

fn int(v: Option<&Value>, what: &str) -> Result<i64, String> {
    v.and_then(Value::as_i64)
        .ok_or_else(|| format!("{what}: int"))
}

fn boolean(v: Option<&Value>, what: &str) -> Result<bool, String> {
    v.and_then(Value::as_bool)
        .ok_or_else(|| format!("{what}: bool"))
}

fn num01(v: Option<&Value>, what: &str) -> Result<f64, String> {
    match v.and_then(Value::as_f64) {
        Some(x) if (0.0..=1.0).contains(&x) => Ok(x),
        _ => Err(format!("{what}: 0..1")),
    }
}

fn seconds(v: Option<&Value>, what: &str) -> Result<f64, String> {
    match v.and_then(Value::as_f64) {
        Some(x) if (0.0..=MAX_SECONDS).contains(&x) => Ok(x),
        _ => Err(format!("{what}: seconds")),
    }
}

fn media_length(v: Option<&Value>) -> Result<MediaLength, String> {
    match v.and_then(Value::as_str) {
        Some("live") => Ok(MediaLength::Live),
        Some("unknown") => Ok(MediaLength::Unknown),
        _ => seconds(v, "duration").map(MediaLength::Seconds),
    }
}

/// 無ければ既定の値、あれば形を確かめる(Python の `d.get(key, 既定)` のあとの確かめ)。
fn or_default<T>(
    obj: &Map<String, Value>,
    key: &str,
    default: T,
    check: impl FnOnce(Option<&Value>) -> Result<T, String>,
) -> Result<T, String> {
    match obj.get(key) {
        None => Ok(default),
        some => check(some),
    }
}

/// 先頭から n 文字(Python の `s[:n]`。バイトでなく文字で数える)。
fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn parse_target(t: &Map<String, Value>) -> Result<Target, String> {
    let gen_id = t
        .get("gen")
        .and_then(Value::as_str)
        .ok_or("target: gen")?
        .to_owned();
    Ok(Target {
        frame_id: int(t.get("frameId"), "frameId")?,
        gen_id,
        eid: int(t.get("eid"), "eid")?,
        volume: num01(t.get("volume"), "volume")?,
        muted: boolean(t.get("muted"), "muted")?,
        paused: boolean(t.get("paused"), "paused")?,
        current_time: or_default(t, "currentTime", 0.0, |v| seconds(v, "currentTime"))?,
        duration: or_default(t, "duration", MediaLength::Unknown, media_length)?,
        seekable: or_default(t, "seekable", false, |v| boolean(v, "seekable"))?,
        // "advancing" があれば、null でも bool でなければ断る(Python の `"advancing" in t`)。
        advancing: or_default(t, "advancing", None, |v| boolean(v, "advancing").map(Some))?,
    })
}

fn parse_diag(v: Option<&Value>) -> Option<Diag> {
    let d = v?.as_object()?;
    // 4つとも 0 以上の整数のときだけ受け取る。どれかが違えば、診断の情報だけを捨てる。
    let get = |k: &str| d.get(k).and_then(Value::as_i64).filter(|n| *n >= 0);
    Some(Diag {
        snapshot_seq: get("snapshotSeq")?,
        sample_seq: get("sampleSeq")?,
        sample_at: get("sampleAt")?,
        sent_at: get("sentAt")?,
    })
}

/// タブ1件を読む。形が違えば Err。
pub fn parse_tab(v: &Value) -> Result<TabInfo, String> {
    let d = v.as_object().ok_or("tab")?;
    let title = or_default(d, "title", String::new(), |v| {
        v.and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "title: str".to_owned())
    })?;
    let mut favicon = or_default(d, "favicon", String::new(), |v| {
        v.and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "favicon: str".to_owned())
    })?;
    // ページが決めた URL は使わない(読みに行かない)。画像の data URL だけ受け取る。
    if favicon.chars().count() > MAX_FAVICON
        || (!favicon.is_empty() && !favicon.starts_with("data:image/"))
    {
        favicon.clear();
    }
    let target = match d.get("target") {
        None | Some(Value::Null) => None,
        Some(Value::Object(t)) => Some(parse_target(t)?),
        Some(_) => return Err("target".to_owned()),
    };
    Ok(TabInfo {
        id: int(d.get("id"), "id")?,
        window_id: int(d.get("windowId"), "windowId")?,
        index: int(d.get("index"), "index")?,
        title: take_chars(&title, 500),
        favicon,
        audible: boolean(d.get("audible"), "audible")?,
        muted: boolean(d.get("muted"), "muted")?,
        discarded: boolean(d.get("discarded"), "discarded")?,
        frozen: boolean(d.get("frozen"), "frozen")?,
        target,
        kept: or_default(d, "kept", false, |v| boolean(v, "kept"))?,
        diag: parse_diag(d.get("diag")),
    })
}

/// `{"type": "tabs", "tabs": [...]}` を読む。一覧そのものが違えば Err、形の違う1件だけなら飛ばす。
pub fn parse_tabs(msg: &Value) -> Result<Vec<TabInfo>, String> {
    let tabs = msg.get("tabs").and_then(Value::as_array).ok_or("tabs")?;
    if tabs.len() > MAX_TABS {
        return Err("tabs: too many".to_owned());
    }
    Ok(tabs.iter().filter_map(|t| parse_tab(t).ok()).collect())
}

/// 接続を受けてよければ None、断るなら理由。Host も確かめる(DNS の付け替えで、よそのページから
/// 127.0.0.1 へ届かせる手口への備え)。
pub fn check_request(origin: Option<&str>, host: Option<&str>, port: u16) -> Option<String> {
    if origin != Some(ALLOWED_ORIGIN) {
        return Some(format!("origin {origin:?}"));
    }
    let ok = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !host.is_some_and(|h| ok.iter().any(|o| o == h)) {
        return Some(format!("host {host:?}"));
    }
    None
}

/// 命令の種類ごとの期限(SPEC §5: 再生・一時停止は 5秒、ほかは 2秒)。
pub fn deadline_for(op: &str) -> Duration {
    match op {
        "play" | "pause" => PLAY_TIMEOUT,
        "soloTabStart" | "soloTabRestore" => SOLO_TIMEOUT,
        _ => COMMAND_TIMEOUT,
    }
}

// ---------------------------------------------------------------- スレッドと GUI の間

/// 通信のスレッドから GUI への知らせ。
#[derive(Debug, Clone, PartialEq)]
enum Packet {
    Connected,
    Disconnected(String),
    Hello {
        proto: Option<i64>,
        ext: String,
    },
    Tabs(Vec<TabInfo>),
    Result {
        id: u64,
        ok: bool,
        error: String,
    },
    SoloTabInvalidated(String),
    /// 送れなかった命令(つながっていない・書けなかった)。
    SendFailed {
        id: u64,
        why: &'static str,
    },
    Log {
        warn: bool,
        text: String,
    },
}

/// GUI から通信のスレッドへの頼み。
#[derive(Debug)]
enum Outgoing {
    Command { id: u64, text: String },
    Config(String),
    Resync,
    Stop,
}

struct Shared {
    packets: Mutex<VecDeque<Packet>>,
    notify: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn send(&self, p: Packet) {
        self.packets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(p);
        (self.notify)();
    }
}

/// GUI が受け取る出来事(Python 版の Signal の代わり)。
#[derive(Debug, Clone, PartialEq)]
pub enum BridgeEvent {
    Connection(bool),
    /// None: hello 待ち・切断、Some(true): 版が一致、Some(false): 不一致。
    Protocol(Option<bool>),
    /// タブの一覧。切れたら空の一覧が届く。
    Tabs(Vec<TabInfo>),
    /// 命令の結果(番号・成否・理由)。
    Result {
        id: u64,
        ok: bool,
        error: String,
    },
    SoloTabInvalidated(String),
    /// ログに書くこと(lib はログを持たないので、窓の側が書く)。
    Log {
        warn: bool,
        text: String,
    },
}

// ---------------------------------------------------------------- 通信のスレッド

type Socket = WebSocket<TcpStream>;

fn run(listener: TcpListener, port: u16, rx: Receiver<Outgoing>, shared: Arc<Shared>) {
    let mut conn: Option<Socket> = None;
    let mut config: Option<String> = None;
    loop {
        // 1. GUI からの頼み
        loop {
            match rx.try_recv() {
                Ok(Outgoing::Stop) | Err(TryRecvError::Disconnected) => {
                    if let Some(mut ws) = conn.take() {
                        let _ = ws.close(None);
                        let _ = ws.flush();
                    }
                    return;
                }
                Ok(Outgoing::Command { id, text }) => match conn.as_mut() {
                    // 切れている間の命令は溜めない。
                    None => shared.send(Packet::SendFailed {
                        id,
                        why: "disconnected",
                    }),
                    Some(ws) => {
                        if ws.send(Message::text(text)).is_err() {
                            shared.send(Packet::SendFailed {
                                id,
                                why: "send failed",
                            });
                        }
                    }
                },
                Ok(Outgoing::Config(text)) => {
                    if let Some(ws) = conn.as_mut() {
                        let _ = ws.send(Message::text(text.clone()));
                    }
                    config = Some(text); // つなぎ直したときにも送る
                }
                Ok(Outgoing::Resync) => {
                    if let Some(ws) = conn.as_mut() {
                        let _ = ws.send(Message::text(json!({"type": "resync"}).to_string()));
                    }
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        // 2. 新しい接続
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(mut ws) = handshake(stream, port, &shared) {
                    if let Some(mut old) = conn.take() {
                        // 新しい接続が来たら古い方を閉じる(拡張の読み込み直しのあと、古い接続が残っていても)。
                        let _ = old.close(None);
                        let _ = old.flush();
                    }
                    shared.send(Packet::Log {
                        warn: false,
                        text: "bridge: connected".to_owned(),
                    });
                    shared.send(Packet::Connected);
                    if let Some(c) = &config {
                        let _ = ws.send(Message::text(c.clone()));
                    }
                    conn = Some(ws);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => shared.send(Packet::Log {
                warn: true,
                text: format!("bridge: accept failed: {e}"),
            }),
        }
        // 3. 受け取る(つながっていなければ、少し待つだけ)
        match conn.as_mut() {
            None => std::thread::sleep(POLL),
            Some(ws) => match ws.read() {
                Ok(Message::Text(text)) => dispatch(text.as_str(), &shared),
                Ok(_) => {} // バイナリ・ping・pong は使わない(ping への返事は tungstenite がする)
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) => {
                    let why = match e {
                        tungstenite::Error::ConnectionClosed => "ConnectionClosed".to_owned(),
                        tungstenite::Error::AlreadyClosed => "AlreadyClosed".to_owned(),
                        other => format!("{other}"),
                    };
                    conn = None;
                    shared.send(Packet::Disconnected(why));
                }
            },
        }
    }
}

/// つなぐときのやりとり。Origin・Host が違えば 403 で断る。
fn handshake(stream: TcpStream, port: u16, shared: &Shared) -> Option<Socket> {
    // 待ち受けを止めずに回すため、待ち受けの口は「待たない」形にしてある。受けた接続は待つ形に戻し、
    // やりとりの間だけ長めに待つ。
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT)).ok()?;
    let _ = stream.set_nodelay(true);
    let mut refused: Option<String> = None;
    let callback = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        let header = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        match check_request(header("Origin"), header("Host"), port) {
            None => Ok(resp),
            Some(why) => {
                refused = Some(why);
                let mut deny = ErrorResponse::new(Some("Forbidden\n".to_owned()));
                *deny.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
                Err(deny)
            }
        }
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    // 失敗の値(HandshakeError)は、やりとりの途中の状態ごと callback を抱えている。callback は refused を
    // 借りているので、先に `.ok()` で失敗の値を捨ててから refused を読む(借用の決まり)。
    let ws = tungstenite::accept_hdr_with_config(stream, callback, Some(config)).ok();
    if let Some(why) = refused {
        shared.send(Packet::Log {
            warn: true,
            text: format!("bridge: refused {why}"),
        });
        return None;
    }
    let ws = ws?;
    // 読むときは短く待って、頼みごとを見に戻る。
    ws.get_ref().set_read_timeout(Some(POLL)).ok()?;
    Some(ws)
}

/// 受け取った1通を読む。形の違うものは捨てる。
fn dispatch(raw: &str, shared: &Shared) {
    let Ok(msg) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    if !msg.is_object() {
        return;
    }
    let s = |k: &str| msg.get(k).and_then(Value::as_str);
    match s("type") {
        Some("hello") => shared.send(Packet::Hello {
            proto: msg.get("proto").and_then(Value::as_i64),
            ext: take_chars(s("ext").unwrap_or(""), 50),
        }),
        Some("tabs") => {
            if let Ok(tabs) = parse_tabs(&msg) {
                shared.send(Packet::Tabs(tabs));
            }
        }
        Some("result") => {
            if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                shared.send(Packet::Result {
                    id,
                    ok: msg.get("ok") == Some(&Value::Bool(true)),
                    error: take_chars(s("error").unwrap_or(""), 200),
                });
            }
        }
        Some("log") => {
            if let Some(text) = s("msg") {
                shared.send(Packet::Log {
                    warn: false,
                    text: format!("ext: {}", take_chars(text, 300).replace('\n', " ")),
                });
            }
        }
        Some("soloTabInvalidated") => {
            if let Some(reason) = s("reason") {
                shared.send(Packet::SoloTabInvalidated(take_chars(reason, 200)));
            }
        }
        // ping は拡張の裏の処理を生かすための送信。返事は要らない。
        _ => {}
    }
}

// ---------------------------------------------------------------- GUI の側の窓口

/// GUI の側の窓口。GUI のスレッドだけが持つ。
pub struct BridgeService {
    port: u16,
    shared: Arc<Shared>,
    tx: Option<Sender<Outgoing>>,
    thread: Option<JoinHandle<()>>,
    last_id: u64,
    /// 返事を待っている命令(番号 → 期限)。
    pending: HashMap<u64, Instant>,
    connected: bool,
    peer_proto: Option<i64>,
    command_timeout: Duration,
    play_timeout: Duration,
    outbox: Vec<BridgeEvent>,
}

impl BridgeService {
    /// `port` が 0 なら、空いている口を使う(テスト用)。`notify` は通信のスレッドから呼ばれる。
    pub fn new(port: u16, notify: impl Fn() + Send + Sync + 'static) -> Self {
        BridgeService {
            port,
            shared: Arc::new(Shared {
                packets: Mutex::new(VecDeque::new()),
                notify: Box::new(notify),
            }),
            tx: None,
            thread: None,
            last_id: 0,
            pending: HashMap::new(),
            connected: false,
            peer_proto: None,
            command_timeout: COMMAND_TIMEOUT,
            play_timeout: PLAY_TIMEOUT,
            outbox: Vec::new(),
        }
    }

    /// 期限を短くする(テスト用。Python 版のテストが定数を書き換えていた代わり)。
    pub fn set_timeouts(&mut self, command: Duration, play: Duration) {
        self.command_timeout = command;
        self.play_timeout = play;
    }

    /// 待ち受けを始める。口が使われていれば Err(Python 版が動いているときなど)。
    pub fn start(&mut self) -> std::io::Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", self.port))?;
        listener.set_nonblocking(true)?;
        self.port = listener.local_addr()?.port();
        let (tx, rx) = mpsc::channel();
        let shared = Arc::clone(&self.shared);
        let port = self.port;
        let handle = std::thread::Builder::new()
            .name("otosata-bridge".to_owned())
            .spawn(move || run(listener, port, rx, shared))?;
        self.tx = Some(tx);
        self.thread = Some(handle);
        Ok(())
    }

    /// 待ち受けている口(`new` に 0 を渡したときは、実際に使っている口)。
    pub fn port(&self) -> u16 {
        self.port
    }

    /// 通信のスレッドを止めて、終わるのを待つ。
    pub fn stop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Outgoing::Stop);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    pub fn connected(&self) -> bool {
        self.connected
    }

    /// 拡張の通信の版が一致しているか(hello がまだなら None)。
    pub fn protocol_ok(&self) -> Option<bool> {
        self.peer_proto.map(|p| p == PROTO)
    }

    fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// 命令を送り、番号を返す。結果は `pump()` の `BridgeEvent::Result` で届く。
    pub fn send_command(&mut self, op: &str, tab: i64, fields: Map<String, Value>) -> u64 {
        let id = self.new_id();
        let Some(tx) = &self.tx else {
            self.outbox.push(BridgeEvent::Result {
                id,
                ok: false,
                error: "not started".to_owned(),
            });
            return id;
        };
        let mut msg = Map::new();
        msg.insert("type".to_owned(), json!("cmd"));
        msg.insert("id".to_owned(), json!(id));
        msg.insert("op".to_owned(), json!(op));
        msg.insert("tab".to_owned(), json!(tab));
        msg.extend(fields);
        // 期限は deadline_for の決まりどおり。テストで短くした期限があれば、そちらを使う。
        let timeout = match deadline_for(op) {
            PLAY_TIMEOUT => self.play_timeout,
            COMMAND_TIMEOUT => self.command_timeout,
            other => other,
        };
        self.pending.insert(id, Instant::now() + timeout);
        let text = Value::Object(msg).to_string();
        if tx.send(Outgoing::Command { id, text }).is_err() {
            self.pending.remove(&id);
            self.outbox.push(BridgeEvent::Result {
                id,
                ok: false,
                error: "not started".to_owned(),
            });
        }
        id
    }

    /// 拡張へ設定を渡す。つながっていなければ、次につないだときに送る。
    pub fn set_config(&mut self, keep_played: bool, release_minutes: i64, debug_tab_time: bool) {
        let text = json!({
            "type": "config",
            "keepPlayed": keep_played,
            "releaseMinutes": release_minutes,
            "debugTabTime": debug_tab_time,
        })
        .to_string();
        if let Some(tx) = &self.tx {
            let _ = tx.send(Outgoing::Config(text));
        }
    }

    /// 拡張に、全部の状態を送り直してもらう。
    pub fn resync(&mut self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Outgoing::Resync);
        }
    }

    // 便利な形(Python 版と同じ)

    fn target_fields(tab: &TabInfo) -> Option<Map<String, Value>> {
        let t = tab.target.as_ref()?;
        let mut m = Map::new();
        m.insert("frameId".to_owned(), json!(t.frame_id));
        m.insert("gen".to_owned(), json!(t.gen_id));
        m.insert("eid".to_owned(), json!(t.eid));
        Some(m)
    }

    /// 選んだ要素の音量。対象の要素が無ければ送らない(None)。
    pub fn set_tab_volume(&mut self, tab: &TabInfo, value: f64) -> Option<u64> {
        let mut f = Self::target_fields(tab)?;
        f.insert("value".to_owned(), json!(value.clamp(0.0, 1.0)));
        Some(self.send_command("volume", tab.id, f))
    }

    /// タブ全体のミュート。
    pub fn set_tab_mute(&mut self, tab: &TabInfo, muted: bool) -> u64 {
        let mut f = Map::new();
        f.insert("value".to_owned(), json!(muted));
        self.send_command("mute", tab.id, f)
    }

    pub fn activate_tab(&mut self, tab: &TabInfo) -> u64 {
        self.send_command("activate", tab.id, Map::new())
    }

    pub fn play_tab(&mut self, tab: &TabInfo, play: bool) -> Option<u64> {
        let f = Self::target_fields(tab)?;
        Some(self.send_command(if play { "play" } else { "pause" }, tab.id, f))
    }

    /// シーク。`relative` なら今の位置から。絶対の位置は 0 より前にしない。
    pub fn seek_tab(&mut self, tab: &TabInfo, value: f64, relative: bool) -> Option<u64> {
        let mut f = Self::target_fields(tab)?;
        let mut value = value.clamp(-MAX_SECONDS, MAX_SECONDS);
        if !relative {
            value = value.max(0.0);
        }
        f.insert("value".to_owned(), json!(value));
        f.insert("relative".to_owned(), json!(relative));
        Some(self.send_command("seek", tab.id, f))
    }

    pub fn start_tab_solo(&mut self, tab: &TabInfo) -> u64 {
        if self.protocol_ok() != Some(true) {
            return self.refuse_tab_solo();
        }
        let mut f = Map::new();
        f.insert("windowId".to_owned(), json!(tab.window_id));
        self.send_command("soloTabStart", tab.id, f)
    }

    pub fn restore_tab_solo(&mut self, tab_id: i64) -> u64 {
        if self.protocol_ok() != Some(true) {
            return self.refuse_tab_solo();
        }
        self.send_command("soloTabRestore", tab_id, Map::new())
    }

    /// 版が違うときは、タブのソロだけを送らない。失敗は次の pump() で届ける(呼び出し元が番号を
    /// 覚えてから届くように。Python 版の QTimer.singleShot(0) と同じ)。
    fn refuse_tab_solo(&mut self) -> u64 {
        let id = self.new_id();
        self.outbox.push(BridgeEvent::Result {
            id,
            ok: false,
            error: ERR_PROTO.to_owned(),
        });
        id
    }

    /// 届いたものを受け取り、期限を確かめて、溜まった出来事を返す。合図のたびと、50ms ごとに呼ぶ。
    pub fn pump(&mut self) -> Vec<BridgeEvent> {
        let packets: Vec<Packet> = self
            .shared
            .packets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for p in packets {
            self.deliver(p);
        }
        self.check_deadlines(Instant::now());
        std::mem::take(&mut self.outbox)
    }

    fn check_deadlines(&mut self, now: Instant) {
        let mut late: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, d)| now >= **d)
            .map(|(id, _)| *id)
            .collect();
        late.sort();
        for id in late {
            self.pending.remove(&id);
            self.outbox.push(BridgeEvent::Result {
                id,
                ok: false,
                error: "timeout".to_owned(),
            });
        }
    }

    fn deliver(&mut self, p: Packet) {
        match p {
            Packet::Connected => {
                self.connected = true;
                self.peer_proto = None;
                self.outbox.push(BridgeEvent::Connection(true));
                self.outbox.push(BridgeEvent::Protocol(None));
            }
            Packet::Disconnected(why) => {
                self.connected = false;
                self.peer_proto = None;
                self.outbox.push(BridgeEvent::Log {
                    warn: false,
                    text: format!("bridge: closed ({why})"),
                });
                // 返事を待っていた命令は、切れた時点で失敗にする。
                let mut ids: Vec<u64> = self.pending.drain().map(|(id, _)| id).collect();
                ids.sort();
                for id in ids {
                    self.outbox.push(BridgeEvent::Result {
                        id,
                        ok: false,
                        error: "disconnected".to_owned(),
                    });
                }
                self.outbox.push(BridgeEvent::Log {
                    warn: false,
                    text: "bridge: disconnected".to_owned(),
                });
                self.outbox.push(BridgeEvent::Connection(false));
                self.outbox.push(BridgeEvent::Protocol(None));
                self.outbox.push(BridgeEvent::Tabs(Vec::new()));
            }
            Packet::Hello { proto, ext } => {
                self.peer_proto = proto;
                let ok = proto == Some(PROTO);
                self.outbox.push(BridgeEvent::Log {
                    warn: !ok,
                    text: if ok {
                        format!("bridge: hello proto={PROTO} ext={ext}")
                    } else {
                        format!("bridge: protocol mismatch {proto:?} != {PROTO} ext={ext}")
                    },
                });
                self.outbox.push(BridgeEvent::Protocol(Some(ok)));
            }
            Packet::Tabs(tabs) => self.outbox.push(BridgeEvent::Tabs(tabs)),
            Packet::Result { id, ok, error } => {
                // 期限を過ぎた・知らない番号の返事は捨てる。
                if self.pending.remove(&id).is_some() {
                    self.outbox.push(BridgeEvent::Result { id, ok, error });
                }
            }
            Packet::SendFailed { id, why } => {
                if self.pending.remove(&id).is_some() {
                    self.outbox.push(BridgeEvent::Result {
                        id,
                        ok: false,
                        error: why.to_owned(),
                    });
                }
            }
            Packet::SoloTabInvalidated(reason) => {
                self.outbox.push(BridgeEvent::SoloTabInvalidated(reason));
            }
            Packet::Log { warn, text } => self.outbox.push(BridgeEvent::Log { warn, text }),
        }
    }
}

impl Drop for BridgeService {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests;
