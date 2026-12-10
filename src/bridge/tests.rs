//! Python 版 `tests/test_bridge.py` の移植(31件)。テストの名前は、元のクラス名を頭に付けた形
//! (`ParseTest` → `parse_`、`CommandDeadlineTest` → `command_deadline_`、`BridgeTest` → `bridge_`)。
//!
//! BridgeTest は Python 版と同じく、本物の受け口を空いている口で立て、拡張のふりをした接続
//! (tungstenite のクライアント)で確かめる。

use std::net::TcpStream;
use std::thread;

use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;

use super::*;

fn tab_json() -> Value {
    json!({"id": 7, "windowId": 1, "index": 0, "title": "動画", "favicon": "data:image/png;base64,AAAA",
           "audible": true, "muted": false, "discarded": false, "frozen": false,
           "target": {"frameId": 0, "gen": "g1", "eid": 3, "volume": 0.5, "muted": false, "paused": false}})
}

/// Python 版の `tab(**o)`: 既定のタブの一部を差し替える。
fn tab_with(over: Value) -> Value {
    let mut t = tab_json();
    for (k, v) in over.as_object().unwrap() {
        t[k] = v.clone();
    }
    t
}

/// 既定の target の一部を差し替えたタブ。
fn tab_target(over: Value) -> Value {
    let mut target = tab_json()["target"].clone();
    for (k, v) in over.as_object().unwrap() {
        target[k] = v.clone();
    }
    tab_with(json!({ "target": target }))
}

fn parsed(v: Value) -> TabInfo {
    parse_tab(&v).unwrap()
}

// ---- ParseTest

#[test]
fn parse_advancing_bool_and_absent_legacy_field() {
    for value in [false, true] {
        let t = parsed(tab_target(json!({ "advancing": value })));
        assert_eq!(t.target.unwrap().advancing, Some(value));
    }
    assert_eq!(parsed(tab_json()).target.unwrap().advancing, None);
}

#[test]
fn parse_bad_advancing_drops_only_bad_tab() {
    for value in [
        json!(null),
        json!(0),
        json!(1),
        json!("false"),
        json!([]),
        json!({}),
    ] {
        let bad = tab_target(json!({ "advancing": value.clone() }));
        assert!(parse_tab(&bad).is_err(), "{value}");
        let ids: Vec<i64> = parse_tabs(&json!({"tabs": [bad, tab_with(json!({"id": 8}))]}))
            .unwrap()
            .iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, [8], "{value}");
    }
}

#[test]
fn parse_protocol_is_five() {
    assert_eq!(PROTO, 5);
}

#[test]
fn parse_ok() {
    let t = parsed(tab_json());
    assert_eq!(t.id, 7);
    let target = t.target.unwrap();
    assert_eq!(target.eid, 3);
    assert!((target.volume - 0.5).abs() < 1e-9);
}

#[test]
fn parse_no_target() {
    assert_eq!(parsed(tab_with(json!({"target": null}))).target, None);
}

#[test]
fn parse_debug_sample_metadata_is_validated() {
    let data = json!({"snapshotSeq": 7, "sampleSeq": 4, "sampleAt": 123456, "sentAt": 123999});
    assert_eq!(
        parsed(tab_with(json!({ "diag": data.clone() }))).diag,
        Some(Diag {
            snapshot_seq: 7,
            sample_seq: 4,
            sample_at: 123456,
            sent_at: 123999
        })
    );
    let mut bad = data;
    bad["sampleSeq"] = json!("4");
    assert_eq!(parsed(tab_with(json!({ "diag": bad }))).diag, None);
}

#[test]
fn parse_favicon_must_be_data_image() {
    assert_eq!(
        parsed(tab_with(json!({"favicon": "https://evil.example/x.png"}))).favicon,
        ""
    );
    let big = format!("data:image/png;base64,{}", "A".repeat(MAX_FAVICON));
    assert_eq!(parsed(tab_with(json!({ "favicon": big }))).favicon, "");
}

#[test]
fn parse_bad_types_rejected() {
    let bad_target =
        json!({"frameId": 0, "gen": "g", "eid": 1, "volume": 1.5, "muted": false, "paused": false});
    for bad in [
        tab_with(json!({"id": "7"})),
        tab_with(json!({"id": true})),
        tab_with(json!({"audible": 1})),
        tab_with(json!({ "target": bad_target })),
        tab_with(json!({"title": 5})),
    ] {
        assert!(parse_tab(&bad).is_err(), "{bad}");
    }
}

#[test]
fn parse_bad_entry_is_dropped_not_all() {
    let tabs = parse_tabs(&json!({"tabs": [tab_json(), tab_with(json!({"id": "x"})), "nope", tab_with(json!({"id": 8}))]}))
        .unwrap();
    assert_eq!(tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [7, 8]);
}

#[test]
fn parse_too_many_tabs() {
    let tabs = vec![tab_json(); MAX_TABS + 1];
    assert!(parse_tabs(&json!({ "tabs": tabs })).is_err());
}

#[test]
fn parse_playback_fields() {
    let t = parsed(tab_with(
        json!({"kept": true, "target": {"frameId": 0, "gen": "g", "eid": 1, "volume": 0.5,
        "muted": false, "paused": true, "currentTime": 12.5, "duration": 600, "seekable": true}}),
    ));
    let target = t.target.unwrap();
    assert_eq!(
        (target.current_time, target.duration, target.seekable),
        (12.5, MediaLength::Seconds(600.0), true)
    );
    assert!(t.kept);
    for (d, want) in [
        ("live", MediaLength::Live),
        ("unknown", MediaLength::Unknown),
    ] {
        let t = parsed(tab_target(json!({ "duration": d })));
        assert_eq!(t.target.unwrap().duration, want);
    }
}

#[test]
fn parse_old_extension_without_playback_fields() {
    let t = parsed(tab_json()); // 1c の拡張の形(currentTime などが無い)
    let target = t.target.unwrap();
    assert_eq!(
        (
            target.current_time,
            target.duration,
            target.seekable,
            t.kept
        ),
        (0.0, MediaLength::Unknown, false, false)
    );
}

#[test]
fn parse_bad_playback_fields_rejected() {
    // Python 版の {"currentTime": NaN} は、JSON(serde_json)では NaN を書けない(拡張の JSON.stringify も
    // NaN を null にする)。null として確かめる。
    for bad in [
        json!({"currentTime": -1}),
        json!({"currentTime": "1"}),
        json!({"currentTime": null}),
        json!({"duration": "forever"}),
        json!({ "duration": MAX_SECONDS + 1.0 }),
        json!({"seekable": 1}),
        json!({"currentTime": true}),
    ] {
        assert!(parse_tab(&tab_target(bad.clone())).is_err(), "{bad}");
    }
    assert!(parse_tab(&tab_with(json!({"kept": "yes"}))).is_err());
}

#[test]
fn parse_check_request() {
    let p = 47613;
    let host = format!("127.0.0.1:{p}");
    assert_eq!(check_request(Some(ALLOWED_ORIGIN), Some(&host), p), None);
    assert_eq!(
        check_request(Some(ALLOWED_ORIGIN), Some(&format!("localhost:{p}")), p),
        None
    );
    assert!(check_request(None, Some(&host), p).is_some());
    assert!(check_request(Some("https://example.com"), Some(&host), p).is_some());
    assert!(
        check_request(
            Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            Some(&host),
            p
        )
        .is_some()
    );
    // DNS の付け替え対策
    assert!(check_request(Some(ALLOWED_ORIGIN), Some(&format!("evil.example:{p}")), p).is_some());
    assert!(
        check_request(
            Some(ALLOWED_ORIGIN),
            Some(&format!("127.0.0.1:{}", p + 1)),
            p
        )
        .is_some()
    );
    assert!(check_request(Some(ALLOWED_ORIGIN), None, p).is_some());
}

// ---- CommandDeadlineTest

#[test]
fn command_deadline_play_pause_and_other_command_deadlines() {
    // 定数を短くしても気づけるよう、秒数はべた書き。
    for (op, secs) in [
        ("pause", 5.0),
        ("play", 5.0),
        ("seek", 2.0),
        ("volume", 2.0),
        ("mute", 2.0),
        ("activate", 2.0),
    ] {
        assert_eq!(deadline_for(op), Duration::from_secs_f64(secs), "{op}");
    }
    // 窓口が実際に使う期限も同じ(返事を待つ表に入った期限で見る)。
    let mut b = BridgeService::new(0, || {});
    b.start().unwrap();
    let t = parsed(tab_with(json!({"frozen": true})));
    let sent = [
        (b.play_tab(&t, false).unwrap(), 5.0),
        (b.play_tab(&t, true).unwrap(), 5.0),
        (b.seek_tab(&t, 10.0, true).unwrap(), 2.0),
        (b.set_tab_volume(&t, 0.25).unwrap(), 2.0),
        (b.set_tab_mute(&t, true), 2.0),
        (b.activate_tab(&t), 2.0),
    ];
    let now = Instant::now();
    for (id, secs) in sent {
        let left = b.pending[&id].saturating_duration_since(now).as_secs_f64();
        assert!(left <= secs && left > secs - 0.5, "{id}: {left}");
    }
}

// ---- BridgeTest

type Client = WebSocket<TcpStream>;

struct H {
    b: BridgeService,
    events: Vec<BridgeEvent>,
    clients: Vec<Client>,
}

impl H {
    fn new() -> Self {
        let mut b = BridgeService::new(0, || {});
        b.start().unwrap();
        H {
            b,
            events: Vec::new(),
            clients: Vec::new(),
        }
    }

    fn pump(&mut self) {
        let e = self.b.pump();
        self.events.extend(e);
    }

    /// GUI のメッセージループの代わり: 10ms ごとに pump して、条件が満たされるまで(最長 ms)待つ。
    fn until_ms(&mut self, ms: u64, cond: impl Fn(&Self) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_millis(ms);
        loop {
            self.pump();
            if cond(self) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn until(&mut self, cond: impl Fn(&Self) -> bool) -> bool {
        self.until_ms(2000, cond)
    }

    /// 拡張のふりをしてつなぐ。断られたら Err。
    fn connect(&self, origin: Option<&str>) -> Result<Client, tungstenite::Error> {
        let mut req = format!("ws://127.0.0.1:{}", self.b.port())
            .into_client_request()
            .unwrap();
        if let Some(o) = origin {
            req.headers_mut().insert("Origin", o.parse().unwrap());
        }
        let stream = TcpStream::connect(("127.0.0.1", self.b.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        tungstenite::client(req, stream)
            .map(|(ws, _)| ws)
            .map_err(|e| match e {
                tungstenite::HandshakeError::Failure(e) => e,
                tungstenite::HandshakeError::Interrupted(_) => {
                    tungstenite::Error::Io(std::io::Error::other("interrupted"))
                }
            })
    }

    /// つないで、その番号を返す(`self.clients[i]`)。
    fn client(&mut self) -> usize {
        let c = self.connect(Some(ALLOWED_ORIGIN)).unwrap();
        self.clients.push(c);
        self.clients.len() - 1
    }

    fn send(&mut self, i: usize, v: Value) {
        self.clients[i].send(Message::text(v.to_string())).unwrap();
    }

    fn send_raw(&mut self, i: usize, s: &str) {
        self.clients[i].send(Message::text(s.to_owned())).unwrap();
    }

    /// 拡張の側で1通受け取る(最長 2 秒)。
    fn recv(&mut self, i: usize) -> Value {
        loop {
            match self.clients[i].read().unwrap() {
                Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
                _ => continue,
            }
        }
    }

    fn recv_timeout(&mut self, i: usize, ms: u64) -> Option<Value> {
        self.clients[i]
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(ms)))
            .unwrap();
        let got = match self.clients[i].read() {
            Ok(Message::Text(t)) => Some(serde_json::from_str(t.as_str()).unwrap()),
            _ => None,
        };
        self.clients[i]
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        got
    }

    fn conns(&self) -> Vec<bool> {
        self.events
            .iter()
            .filter_map(|e| match e {
                BridgeEvent::Connection(c) => Some(*c),
                _ => None,
            })
            .collect()
    }

    fn results(&self) -> Vec<(u64, bool, String)> {
        self.events
            .iter()
            .filter_map(|e| match e {
                BridgeEvent::Result { id, ok, error } => Some((*id, *ok, error.clone())),
                _ => None,
            })
            .collect()
    }

    fn has_result(&self, want: (u64, bool, &str)) -> bool {
        self.results()
            .iter()
            .any(|(i, o, e)| (*i, *o, e.as_str()) == want)
    }

    fn last_tabs(&self) -> Option<Vec<TabInfo>> {
        self.events.iter().rev().find_map(|e| match e {
            BridgeEvent::Tabs(t) => Some(t.clone()),
            _ => None,
        })
    }

    fn protocols(&self) -> Vec<Option<bool>> {
        self.events
            .iter()
            .filter_map(|e| match e {
                BridgeEvent::Protocol(p) => Some(*p),
                _ => None,
            })
            .collect()
    }

    fn connected(&mut self) -> bool {
        self.until(|h| h.b.connected())
    }
}

fn t() -> TabInfo {
    parsed(tab_json())
}

#[test]
fn bridge_wrong_origin_refused() {
    let mut h = H::new();
    for origin in [
        None,
        Some("https://example.com"),
        Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
    ] {
        match h.connect(origin) {
            Err(tungstenite::Error::Http(resp)) => assert_eq!(resp.status(), 403, "{origin:?}"),
            other => panic!("{origin:?}: {:?}", other.map(|_| ())),
        }
    }
    thread::sleep(Duration::from_millis(50));
    h.pump();
    assert!(h.conns().is_empty());
    assert!(h.events.iter().any(
        |e| matches!(e, BridgeEvent::Log { warn: true, text } if text.starts_with("bridge: refused"))
    ));
}

#[test]
fn bridge_tabs_flow() {
    let mut h = H::new();
    let c = h.client();
    assert!(h.until(|h| h.conns() == [true]));
    h.send(
        c,
        json!({"type": "tabs", "tabs": [tab_json(), tab_with(json!({"id": "bad"}))]}),
    );
    assert!(h.until(|h| h.last_tabs().is_some()));
    let ids: Vec<i64> = h.last_tabs().unwrap().iter().map(|t| t.id).collect();
    assert_eq!(ids, [7]);
}

#[test]
fn bridge_garbage_is_ignored() {
    let mut h = H::new();
    let c = h.client();
    h.send_raw(c, "not json");
    h.send(c, json!([1, 2]));
    h.send(c, json!({"type": "tabs", "tabs": "x"}));
    h.send(c, json!({"type": "tabs", "tabs": [tab_json()]}));
    assert!(h.until(|h| h.last_tabs().is_some()));
    assert!(h.b.connected());
}

#[test]
fn bridge_command_roundtrip() {
    let mut h = H::new();
    let c = h.client();
    assert!(h.connected());
    let cid = h.b.set_tab_volume(&t(), 0.25).unwrap();
    assert_eq!(
        h.recv(c),
        json!({"type": "cmd", "id": cid, "op": "volume", "tab": 7, "value": 0.25,
               "frameId": 0, "gen": "g1", "eid": 3})
    );
    h.send(
        c,
        json!({"type": "result", "id": cid, "ok": true, "error": ""}),
    );
    assert!(h.until(|h| !h.results().is_empty()));
    assert_eq!(h.results(), [(cid, true, String::new())]);
}

#[test]
fn bridge_volume_is_clamped_and_needs_target() {
    let mut h = H::new();
    let c = h.client();
    assert!(h.connected());
    h.b.set_tab_volume(&t(), 3.0);
    assert_eq!(h.recv(c)["value"], json!(1.0));
    assert_eq!(
        h.b.set_tab_volume(&parsed(tab_with(json!({"target": null}))), 0.5),
        None
    );
}

#[test]
fn bridge_mute_and_activate_messages() {
    let mut h = H::new();
    let c = h.client();
    assert!(h.connected());
    h.b.set_tab_mute(&t(), true);
    assert_eq!(h.recv(c)["op"], "mute");
    h.b.activate_tab(&t());
    assert_eq!(h.recv(c)["op"], "activate");
}

#[test]
fn bridge_protocol_mismatch_blocks_only_tab_solo_commands() {
    let mut h = H::new();
    let c = h.client();
    assert!(h.connected());
    h.send(c, json!({"type": "hello", "proto": 4, "ext": "0.5.0"}));
    assert!(h.until(|h| h.protocols().last() == Some(&Some(false))));
    let cid = h.b.start_tab_solo(&t());
    assert!(h.until(|h| h.results().iter().any(|r| r.0 == cid)));
    let last = h.results().last().unwrap().clone();
    assert!(!last.1);
    assert!(last.2.contains("拡張の版が違います"));
    let restore = h.b.restore_tab_solo(7);
    assert!(h.until(|h| h.results().iter().any(|r| r.0 == restore)));
    assert!(!h.results().last().unwrap().1);
    h.b.set_tab_mute(&t(), true); // ほかの命令は送る
    assert_eq!(h.recv(c)["op"], "mute");
    h.send(c, json!({"type": "hello", "proto": PROTO, "ext": "0.6.0"}));
    assert!(h.until(|h| h.protocols().last() == Some(&Some(true))));
    h.b.start_tab_solo(&t());
    assert_eq!(h.recv(c)["op"], "soloTabStart");
}

#[test]
fn bridge_play_pause_seek_messages() {
    let mut h = H::new();
    let c = h.client();
    assert!(h.connected());
    h.b.play_tab(&t(), true);
    let m = h.recv(c);
    assert_eq!(
        (&m["op"], &m["gen"], &m["eid"], &m["frameId"]),
        (&json!("play"), &json!("g1"), &json!(3), &json!(0))
    );
    h.b.play_tab(&t(), false);
    assert_eq!(h.recv(c)["op"], "pause");
    h.b.seek_tab(&t(), -10.0, true);
    let m = h.recv(c);
    assert_eq!(
        (&m["op"], &m["value"], &m["relative"]),
        (&json!("seek"), &json!(-10.0), &json!(true))
    );
    h.b.seek_tab(&t(), -5.0, false); // 絶対位置は 0 より前にしない
    assert_eq!(h.recv(c)["value"], json!(0.0));
    let none = parsed(tab_with(json!({"target": null})));
    assert_eq!(h.b.play_tab(&none, true), None);
    assert_eq!(h.b.seek_tab(&none, 1.0, true), None);
}

#[test]
fn bridge_extension_log_is_written() {
    let mut h = H::new();
    let c = h.client();
    assert!(h.connected());
    h.send(
        c,
        json!({"type": "log", "msg": "tab 5 {\"discarded\":true}\nnext"}),
    );
    h.send(c, json!({"type": "log", "msg": 123})); // 形の違うものは捨てる
    h.send(c, json!({"type": "log", "msg": "x".repeat(1000)}));
    let ext = |h: &H| -> Vec<String> {
        h.events
            .iter()
            .filter_map(|e| match e {
                BridgeEvent::Log { text, .. } if text.starts_with("ext:") => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    assert!(h.until(|h| ext(h).len() >= 2));
    thread::sleep(Duration::from_millis(50));
    h.pump();
    let ext = ext(&h);
    assert_eq!(ext.len(), 2);
    assert!(ext[0].contains("tab 5 {\"discarded\":true} next")); // 1行に収める
    assert!(ext[1].chars().count() <= 320);
}

#[test]
fn bridge_play_waits_longer_than_other_commands() {
    // 再生と一時停止は解凍待ちがある。ほかの命令だけが先に期限切れになる。
    let mut h = H::new();
    h.b.set_timeouts(Duration::from_millis(200), Duration::from_millis(900));
    let c = h.client();
    assert!(h.connected());
    let play = h.b.play_tab(&t(), true).unwrap();
    let pause = h.b.play_tab(&t(), false).unwrap();
    let short = [
        h.b.seek_tab(&t(), 10.0, true).unwrap(),
        h.b.set_tab_volume(&t(), 0.5).unwrap(),
        h.b.set_tab_mute(&t(), true),
        h.b.activate_tab(&t()),
    ];
    for _ in 0..6 {
        h.recv(c);
    }
    assert!(h.until_ms(600, |h| {
        short.iter().all(|id| h.has_result((*id, false, "timeout")))
    }));
    assert!(!h.results().iter().any(|r| r.0 == play || r.0 == pause));
    assert!(h.until_ms(1500, |h| {
        [play, pause]
            .iter()
            .all(|id| h.has_result((*id, false, "timeout")))
    }));
}

#[test]
fn bridge_pause_receives_result_after_wake_wait() {
    let mut h = H::new();
    let c = h.client();
    assert!(h.connected());
    let tab = parsed(tab_with(json!({"frozen": true})));
    for (ok, error) in [(false, "still frozen"), (true, "")] {
        let cid = h.b.play_tab(&tab, false).unwrap();
        let msg = h.recv(c);
        assert_eq!((&msg["op"], &msg["tab"]), (&json!("pause"), &json!(7)));
        // 解凍待ち2秒を過ぎた返事も捨てない(拡張の代役)。
        thread::sleep(Duration::from_millis(2200));
        h.pump();
        assert!(!h.results().iter().any(|r| r.0 == cid));
        h.send(
            c,
            json!({"type": "result", "id": cid, "ok": ok, "error": error}),
        );
        assert!(h.until(|h| h.has_result((cid, ok, error))));
        assert_eq!(
            h.results().iter().filter(|r| r.0 == cid).count(),
            1,
            "{error}"
        );
    }
}

#[test]
fn bridge_config_sent_on_connect_and_on_change() {
    let mut h = H::new();
    h.b.set_config(true, 30, false);
    let c = h.client();
    assert_eq!(
        h.recv(c),
        json!({"type": "config", "keepPlayed": true, "releaseMinutes": 30, "debugTabTime": false})
    );
    h.b.set_config(false, 45, true);
    assert_eq!(
        h.recv(c),
        json!({"type": "config", "keepPlayed": false, "releaseMinutes": 45, "debugTabTime": true})
    );
}

#[test]
fn bridge_timeout() {
    let mut h = H::new();
    h.b.set_timeouts(Duration::from_millis(200), PLAY_TIMEOUT);
    let c = h.client();
    assert!(h.connected());
    let cid = h.b.set_tab_mute(&t(), true);
    h.recv(c);
    assert!(h.until(|h| !h.results().is_empty()));
    assert_eq!(h.results(), [(cid, false, "timeout".to_owned())]);
    h.send(c, json!({"type": "result", "id": cid, "ok": true})); // 遅れた返事は無視
    thread::sleep(Duration::from_millis(100));
    h.pump();
    assert_eq!(h.results().len(), 1);
}

#[test]
fn bridge_disconnect_fails_pending_and_clears_tabs() {
    let mut h = H::new();
    let c = h.client();
    assert!(h.connected());
    h.send(c, json!({"type": "tabs", "tabs": [tab_json()]}));
    let cid = h.b.set_tab_mute(&t(), true);
    h.recv(c);
    let _ = h.clients[c].close(None);
    let _ = h.clients[c].flush();
    assert!(h.until(|h| h.conns() == [true, false]));
    assert!(h.until(|h| h.has_result((cid, false, "disconnected"))));
    assert_eq!(h.last_tabs(), Some(Vec::new()));
}

#[test]
fn bridge_command_while_disconnected_is_not_queued() {
    let mut h = H::new();
    let cid = h.b.set_tab_mute(&t(), true);
    assert!(h.until(|h| !h.results().is_empty()));
    assert_eq!(h.results(), [(cid, false, "disconnected".to_owned())]);
    let c = h.client(); // つないだ後に、さっきの命令が届かないこと
    assert!(h.connected());
    assert_eq!(h.recv_timeout(c, 300), None);
}

#[test]
fn bridge_new_connection_replaces_old() {
    let mut h = H::new();
    let c1 = h.client();
    assert!(h.until(|h| h.conns() == [true]));
    let c2 = h.client();
    assert!(h.until(|h| h.conns() == [true, true]));
    h.b.set_tab_mute(&t(), true);
    assert_eq!(h.recv(c2)["op"], "mute");
    assert!(h.b.connected());
    // 古い方は閉じられている(1c で足した確かめ。Python 版は古い接続を見ていなかった)。
    let closed = matches!(
        h.clients[c1].read(),
        Ok(Message::Close(_))
            | Err(tungstenite::Error::ConnectionClosed
                | tungstenite::Error::AlreadyClosed
                | tungstenite::Error::Io(_))
    );
    assert!(closed);
}

#[test]
fn bridge_seek_value_is_bounded() {
    // 1c で足した確かめ: 相対のシークも、受け取る秒数の上限(MAX_SECONDS)を超えて送らない。
    let mut h = H::new();
    let c = h.client();
    assert!(h.connected());
    h.b.seek_tab(&t(), 1e12, true);
    assert_eq!(h.recv(c)["value"], json!(MAX_SECONDS));
    h.b.seek_tab(&t(), -1e12, true);
    assert_eq!(h.recv(c)["value"], json!(-MAX_SECONDS));
}
