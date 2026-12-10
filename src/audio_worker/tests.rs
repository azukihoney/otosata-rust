//! Python 版 `tests/test_audio_worker.py` のうち、段階1a に割り振った分(計画の 1a の表)。
//! テストの名前は、元のクラス名を頭に付けた形(`EngineTest` → `engine_`、`ServiceTest` → `service_`)。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, ThreadId};

use super::*;
use crate::audio::{AppInfo, Master};

/// 偽のセッション1つ。
#[derive(Debug, Clone, PartialEq)]
struct Rec {
    key: String,
    muted: bool,
    volume: f32,
    endpoint: String,
}

/// テストが開けるまで、ワーカーをそこで止めておく門。3 秒で諦めて失敗にする。
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    cv: Condvar,
    entered: AtomicBool,
}

impl Gate {
    fn pass(&self) -> Result<(), String> {
        self.entered.store(true, Ordering::SeqCst);
        let guard = lock(&self.open);
        let (guard, _) = self
            .cv
            .wait_timeout_while(guard, Duration::from_secs(3), |open| !*open)
            .unwrap_or_else(|e| e.into_inner());
        if *guard {
            Ok(())
        } else {
            Err("test gate".to_owned())
        }
    }

    fn open(&self) {
        *lock(&self.open) = true;
        self.cv.notify_all();
    }

    fn entered(&self) -> bool {
        self.entered.load(Ordering::SeqCst)
    }
}

/// 偽の backend の中身。ワーカーのスレッドとテストのスレッドの両方から触るので、Mutex に入れて共有する。
struct Data {
    endpoint: String,
    sessions: Vec<(String, Rec)>,
    fail: HashSet<String>,
    read_fail: HashSet<String>,
    /// 書いた後に例外(書けているのに、結果が分からない。段階2b)。
    raise_after: HashSet<String>,
    /// 書こうとしたらセッションが消える(R5。段階2b)。
    vanish_on_write: HashSet<String>,
    /// ミュートと切り替えを頼まれた順(("mute", "b:1 false")・("device", "dev-b"))。段階2b。
    order: Vec<(&'static str, String)>,
    /// 既定を替えると、元の出力先のセッションが終わり、新しい出力先に作り直される(Python 版 ExpiringBackend)。
    expire_on_switch: bool,
    /// ミュートを書く手前で待つ門(`mute_gate_value` が Some なら、その値を書くときだけ)。段階2b。
    mute_gate: Option<Arc<Gate>>,
    mute_gate_value: Option<bool>,
    /// 最後に `release_unused` へ渡された「持ち続ける token」。段階2b。
    last_owned: HashSet<String>,
    /// 列挙が途中で欠けた形(complete = false)。段階2b。
    incomplete: bool,
    /// 読み直したときに返す系統(同じ token が別のものを指している形。段階2b)。
    identifiers: HashMap<String, String>,
    /// 列挙に出てこないセッション(まだ生きているが、今回の列挙では見えない。段階2c)。
    hidden: HashSet<String>,
    /// 系統を「頭 + key」にする(Python 版 DurableBackend の identifier)。段階2d。
    id_prefix: Option<String>,
    /// 別の出力先にいる間の解除が、戻る出力先では効いていない形(Python 版 DurableBackend)。段階2d。
    durable: bool,
    /// 参照を捨てると見え方が変わる形(DurableBackend の "held")。
    durable_held: bool,
    /// 古い参照では鳴ると読めるが、本当はミュートのままの token → 捨てた回数。
    durable_hidden: HashMap<String, u32>,
    capture_error: bool,
    capture_error_after_volume: bool,
    devices_error: bool,
    capture_gate: Option<Arc<Gate>>,
    /// 値を読み終えてから待つ門(取り終えた値が、あとで届く形。11/21 査読 R3)。段階2a。
    capture_late_gate: Option<Arc<Gate>>,
    /// 止まっている(鳴っていない)アプリの key(Python 版 ExpiringBackend.active の False)。段階2a。
    inactive: HashSet<String>,
    close_gate: Option<Arc<Gate>>,
    close_error: bool,
    /// ミュートの書き込みは「できた」と返すのに、値が変わらない(読み直しで分かる)。
    mute_does_not_stick: bool,
    /// ミュートを書いた順((token, 値))。
    mute_writes: Vec<(String, bool)>,
    /// 全体の音量への書き込み(段階2a)。
    master_writes: Vec<MasterWrite>,
    /// 読む機器の一覧に足す機器(閉じている間につながった Bluetooth など。段階2a)。
    extra_devices: Vec<Device>,
    created: Option<ThreadId>,
    calls: Vec<(&'static str, ThreadId)>,
    closed: bool,
}

impl Data {
    fn identifier_of(&self, token: &str, key: &str) -> String {
        match &self.id_prefix {
            Some(p) => format!("{p}{key}"),
            None => self.identifiers.get(token).cloned().unwrap_or_default(),
        }
    }

    fn new() -> Self {
        let rec = |key: &str, muted, volume| Rec {
            key: key.to_owned(),
            muted,
            volume,
            endpoint: "dev-a".to_owned(),
        };
        Data {
            endpoint: "dev-a".to_owned(),
            sessions: vec![
                ("a:1".to_owned(), rec("a", false, 0.5)),
                ("b:1".to_owned(), rec("b", false, 0.6)),
                ("c:1".to_owned(), rec("c", true, 0.7)),
                ("system:1".to_owned(), rec("system", false, 0.8)),
            ],
            fail: HashSet::new(),
            read_fail: HashSet::new(),
            raise_after: HashSet::new(),
            vanish_on_write: HashSet::new(),
            order: Vec::new(),
            expire_on_switch: false,
            mute_gate: None,
            mute_gate_value: None,
            last_owned: HashSet::new(),
            incomplete: false,
            identifiers: HashMap::new(),
            hidden: HashSet::new(),
            id_prefix: None,
            durable: false,
            durable_held: false,
            durable_hidden: HashMap::new(),
            capture_error: false,
            capture_error_after_volume: false,
            devices_error: false,
            capture_gate: None,
            capture_late_gate: None,
            inactive: HashSet::new(),
            close_gate: None,
            close_error: false,
            mute_does_not_stick: false,
            mute_writes: Vec::new(),
            master_writes: Vec::new(),
            extra_devices: Vec::new(),
            created: None,
            calls: Vec::new(),
            closed: false,
        }
    }

    fn rec(&mut self, token: &str) -> Option<&mut Rec> {
        self.sessions
            .iter_mut()
            .find(|(t, _)| t == token)
            .map(|(_, r)| r)
    }

    fn add(&mut self, token: &str, key: &str, volume: f32) {
        self.sessions.push((
            token.to_owned(),
            Rec {
                key: key.to_owned(),
                muted: false,
                volume,
                endpoint: "dev-a".to_owned(),
            },
        ));
    }

    fn remove(&mut self, token: &str) {
        self.sessions.retain(|(t, _)| t != token);
    }
}

struct TestBackend(Arc<Mutex<Data>>);

impl TestBackend {
    fn mark(&self, op: &'static str) {
        lock(&self.0).calls.push((op, thread::current().id()));
    }
}

impl Backend for TestBackend {
    fn capture(&mut self) -> Result<AudioFrame, String> {
        self.mark("capture");
        // 門で待つ間は Data を借りない(テストのスレッドが門を開けるときに借りるため)。
        let gate = lock(&self.0).capture_gate.clone();
        if let Some(gate) = gate {
            gate.pass()?;
        }
        let mut d = lock(&self.0);
        if d.capture_error {
            return Err("capture".to_owned());
        }
        let sessions: Vec<SessionValue> = d
            .sessions
            .iter()
            .filter(|(t, r)| r.endpoint == d.endpoint && !d.hidden.contains(t))
            .map(|(t, r)| SessionValue {
                token: t.clone(),
                key: r.key.clone(),
                muted: r.muted,
                identifier: d.identifier_of(t, &r.key),
            })
            .collect();
        let mut apps: Vec<AppInfo> = Vec::new();
        for s in &sessions {
            if apps.iter().any(|a| a.key == s.key) {
                continue;
            }
            let recs: Vec<&Rec> = d
                .sessions
                .iter()
                .filter(|(_, r)| r.key == s.key && r.endpoint == d.endpoint)
                .map(|(_, r)| r)
                .collect();
            apps.push(AppInfo {
                key: s.key.clone(),
                name: s.key.clone(),
                exe: String::new(),
                volume: recs.iter().map(|r| r.volume).fold(0.0, f32::max),
                muted: recs.iter().all(|r| r.muted),
                active: !d.inactive.contains(&s.key),
                session_count: recs.len(),
                is_system: s.key == "system",
                ids: Default::default(),
            });
        }
        let master = (!d.endpoint.is_empty()).then(|| Master {
            device_id: d.endpoint.clone(),
            device_name: format!("output {}", d.endpoint),
            volume: 0.5,
            muted: false,
        });
        let frame = AudioFrame {
            endpoint: d.endpoint.clone(),
            apps,
            master,
            sessions,
            complete: !d.incomplete,
        };
        // 値はここで決まる。届くのは、門が開いた後。
        let late = d.capture_late_gate.take();
        drop(d);
        if let Some(gate) = late {
            gate.pass()?;
        }
        Ok(frame)
    }

    fn session_value(&mut self, token: &str) -> Result<Option<SessionValue>, String> {
        self.mark("session_value");
        let mut d = lock(&self.0);
        if d.read_fail.contains(token) {
            return Err("unknown".to_owned());
        }
        let endpoint = d.endpoint.clone();
        let hidden = d.durable_hidden.contains_key(token);
        let Some(r) = d.rec(token).cloned() else {
            return Ok(None);
        };
        // 持ち続けている古い参照からは「鳴る」と読める(別の出力先にいる間。Python 版 DurableBackend)
        let muted = if hidden && endpoint != "dev-a" {
            false
        } else {
            r.muted
        };
        Ok(Some(SessionValue {
            token: token.to_owned(),
            identifier: d.identifier_of(token, &r.key),
            key: r.key,
            muted,
        }))
    }

    fn set_session_volume(&mut self, token: &str, volume: f32) -> Result<bool, String> {
        self.mark("volume");
        let mut d = lock(&self.0);
        if d.fail.contains(token) {
            return Ok(false);
        }
        let Some(r) = d.rec(token) else {
            return Ok(false);
        };
        r.volume = volume;
        if d.capture_error_after_volume {
            d.capture_error = true;
        }
        Ok(true)
    }

    fn set_session_mute(&mut self, token: &str, muted: bool) -> Result<bool, String> {
        self.mark("mute");
        // 門で待つ間は Data を借りない(テストのスレッドが門を開けるときに借りるため)。
        let gate = {
            let d = lock(&self.0);
            d.mute_gate
                .clone()
                .filter(|_| d.mute_gate_value.is_none_or(|v| v == muted))
        };
        if let Some(gate) = gate {
            gate.pass()?;
        }
        let mut d = lock(&self.0);
        d.order.push(("mute", format!("{token} {muted}")));
        if d.fail.contains(token) {
            return Ok(false);
        }
        if d.vanish_on_write.contains(token) {
            d.remove(token);
            return Ok(false);
        }
        d.mute_writes.push((token.to_owned(), muted));
        let raise = d.raise_after.contains(token);
        let stick = !d.mute_does_not_stick;
        let Some(r) = d.rec(token) else {
            return Ok(false);
        };
        if stick {
            r.muted = muted;
        }
        if raise {
            return Err("after write".to_owned());
        }
        if d.durable {
            let current = d.endpoint.clone();
            let on_other = d.rec(token).unwrap().endpoint != current;
            if !muted && on_other {
                // 古い窓口では解除が効いたように読めるが、戻る出力先ではミュートが残っている
                d.durable_hidden.insert(token.to_owned(), 0);
                d.rec(token).unwrap().muted = true;
            } else {
                d.durable_hidden.remove(token);
            }
        }
        Ok(true)
    }

    fn read_devices(&mut self) -> Result<Vec<Device>, String> {
        self.mark("devices");
        let d = lock(&self.0);
        if d.devices_error {
            return Err("devices".to_owned());
        }
        Ok(["dev-a", "dev-b"]
            .iter()
            .map(|id| Device {
                id: (*id).to_owned(),
                name: id.to_uppercase(),
                is_default: d.endpoint == *id,
            })
            .chain(d.extra_devices.iter().cloned())
            .collect())
    }

    fn set_master(&mut self, endpoint: &str, write: MasterWrite) -> Result<bool, String> {
        self.mark("master");
        let mut d = lock(&self.0);
        if endpoint != d.endpoint {
            return Ok(false);
        }
        d.master_writes.push(write);
        Ok(true)
    }

    fn set_default_device(&mut self, id: &str) -> Result<bool, String> {
        self.mark("device");
        let mut d = lock(&self.0);
        d.order.push(("device", id.to_owned()));
        if d.expire_on_switch {
            let old = d.endpoint.clone();
            for (token, r) in std::mem::take(&mut d.sessions) {
                if r.endpoint == old && r.key != "system" {
                    let moved = Rec {
                        muted: false,
                        endpoint: id.to_owned(),
                        ..r
                    };
                    d.sessions.push((format!("{}:{id}", moved.key), moved));
                } else {
                    d.sessions.push((token, r));
                }
            }
        }
        d.endpoint = id.to_owned();
        Ok(true)
    }

    fn peaks(&mut self) -> Result<(HashMap<String, f32>, f32), String> {
        self.mark("peaks");
        Ok((HashMap::from([("a".to_owned(), 0.3)]), 0.4))
    }

    fn release_unused(&mut self, owned: &HashSet<String>) {
        self.mark("release");
        let mut d = lock(&self.0);
        d.last_owned = owned.clone();
        if d.durable_held {
            let hidden: Vec<String> = d.durable_hidden.keys().cloned().collect();
            for token in hidden {
                if owned.contains(&token) {
                    continue;
                }
                let n = d.durable_hidden.get_mut(&token).unwrap();
                *n += 1;
                // 解除の後の取得1回だけでは足りない(参照を捨てて、やっと見え方が変わる形)
                if *n >= 2 {
                    d.durable_hidden.remove(&token);
                    d.rec(&token).unwrap().muted = false;
                }
            }
        }
    }

    fn close(&mut self) -> Result<(), String> {
        self.mark("close");
        let gate = lock(&self.0).close_gate.clone();
        if let Some(gate) = gate {
            let _ = gate.pass();
        }
        let mut d = lock(&self.0);
        if d.close_error {
            return Err("close".to_owned());
        }
        d.closed = true;
        Ok(())
    }
}

// ---- EngineTest(ワーカーのスレッドを使わず、同期で呼ぶ)----

fn engine() -> (AudioEngine, Arc<Mutex<Data>>) {
    let data = Arc::new(Mutex::new(Data::new()));
    (
        AudioEngine::new(Box::new(TestBackend(Arc::clone(&data)))),
        data,
    )
}

fn request(data: &Arc<Mutex<Data>>, op: Op, key: &str) -> AudioRequest {
    let frame = TestBackend(Arc::clone(data)).capture().unwrap();
    AudioRequest {
        id: 1,
        op,
        key: key.to_owned(),
        endpoint: frame.endpoint.clone(),
        targets: frame
            .sessions
            .iter()
            .map(|s| (s.token.clone(), s.key.clone()))
            .collect(),
        deadline: Instant::now() + Duration::from_secs(10),
    }
}

#[test]
fn engine_same_exe_new_instance_is_not_old_volume_target() {
    let (mut e, data) = engine();
    let req = request(&data, Op::Volume(0.9), "a");
    {
        let mut d = lock(&data);
        d.remove("a:1");
        d.add("a:2", "a", 0.5); // 同じアプリ(key)の、再起動した新しいセッション
    }
    assert_eq!(
        e.execute(&req),
        Err(ExecError::Rejected(ERR_SESSIONS_CHANGED.to_owned()))
    );
    assert_eq!(lock(&data).rec("a:2").unwrap().volume, 0.5);
}

#[test]
fn engine_partial_volume_write_is_failure() {
    let (mut e, data) = engine();
    {
        let mut d = lock(&data);
        d.add("a:2", "a", 0.4);
        d.fail.insert("a:2".to_owned());
    }
    let req = request(&data, Op::Volume(0.9), "a");
    assert_eq!(e.execute(&req), Ok(false));
    let mut d = lock(&data);
    assert_eq!(d.rec("a:1").unwrap().volume, 0.9); // 書けたほうは書いてある
    assert_eq!(d.rec("a:2").unwrap().volume, 0.4);
}

#[test]
fn engine_endpoint_change_rejects_before_writing() {
    // 1a で新しく書いた判断(SPEC §4): 出力先が替わっていたら、書く前に断る。
    let (mut e, data) = engine();
    let req = request(&data, Op::Mute(true), "b");
    lock(&data).endpoint = "dev-b".to_owned();
    assert_eq!(
        e.execute(&req),
        Err(ExecError::Rejected(ERR_ENDPOINT_CHANGED.to_owned()))
    );
    assert!(!lock(&data).rec("b:1").unwrap().muted);
}

#[test]
fn engine_mute_is_confirmed_by_reading_back() {
    let (mut e, data) = engine();
    let req = request(&data, Op::Mute(true), "b");
    assert_eq!(e.execute(&req), Ok(true));
    assert!(lock(&data).rec("b:1").unwrap().muted);
    // 書いたあとの読み直しが分からなければ、成功にしない。
    let req = request(&data, Op::Mute(false), "b");
    lock(&data).read_fail.insert("b:1".to_owned());
    assert_eq!(e.execute(&req), Ok(false));
    // 書けたと返っても、読み直して値が違えば成功にしない。
    lock(&data).read_fail.clear();
    lock(&data).mute_does_not_stick = true;
    assert!(!lock(&data).rec("b:1").unwrap().muted);
    let req = request(&data, Op::Mute(true), "b");
    assert_eq!(e.execute(&req), Ok(false));
    assert!(!lock(&data).rec("b:1").unwrap().muted);
}

// ---- ServiceTest(ワーカーのスレッドを動かす)----

const TEST_TIMEOUT: Duration = Duration::from_millis(150);

struct Harness {
    s: AudioService,
    data: Arc<Mutex<Data>>,
    events: Vec<AudioEvent>,
}

impl Harness {
    fn new() -> Self {
        let data = Arc::new(Mutex::new(Data::new()));
        let for_worker = Arc::clone(&data);
        let factory: Factory = Box::new(move || {
            lock(&for_worker).created = Some(thread::current().id());
            Ok(Box::new(TestBackend(for_worker)) as Box<dyn Backend>)
        });
        let mut h = Harness {
            s: AudioService::new(factory, TEST_TIMEOUT, || {}),
            data,
            events: Vec::new(),
        };
        h.s.start().unwrap();
        assert!(h.until(|h| h.s.is_ready() && !h.s.devices().is_empty()));
        h
    }

    fn pump(&mut self) {
        let events = self.s.pump();
        self.events.extend(events);
    }

    /// GUI のメッセージループの代わり: 5ms ごとに pump して、条件が満たされるまで(最長 3 秒)待つ。
    fn until(&mut self, cond: impl Fn(&Self) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            self.pump();
            if cond(self) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn has(&self, id: u64, status: CommandStatus) -> bool {
        self.events.iter().any(|e| {
            matches!(e, AudioEvent::Command { id: i, status: s, .. } if *i == id && *s == status)
        })
    }

    fn done(&self, id: u64) -> bool {
        self.has(id, CommandStatus::Done) || self.has(id, CommandStatus::Failed)
    }

    fn count(&self, status: CommandStatus) -> usize {
        self.events
            .iter()
            .filter(|e| matches!(e, AudioEvent::Command { status: s, .. } if *s == status))
            .count()
    }

    fn shutdown_results(&self) -> Vec<bool> {
        self.events
            .iter()
            .filter_map(|e| match e {
                AudioEvent::ShutdownFinished(ok) => Some(*ok),
                _ => None,
            })
            .collect()
    }

    fn gate_capture(&self) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        lock(&self.data).capture_gate = Some(Arc::clone(&gate));
        gate
    }

    fn queued_ops(&self) -> Vec<Op> {
        lock(&self.s.shared.commands)
            .iter()
            .map(|r| r.op.clone())
            .collect()
    }
}

impl Drop for Harness {
    /// Python 版の tearDown: 門を開け、失敗の仕掛けを外し、ワーカーが動いていれば終わらせる。
    fn drop(&mut self) {
        {
            let mut d = lock(&self.data);
            for gate in [d.capture_gate.take(), d.close_gate.take()]
                .into_iter()
                .flatten()
            {
                gate.open();
            }
            d.fail.clear();
            d.read_fail.clear();
            d.capture_error = false;
            d.capture_error_after_volume = false;
            d.close_error = false;
        }
        // キューが満杯だと終了の要求も断られる(Python 版と同じ)。断られたら頼み直す。
        let deadline = Instant::now() + Duration::from_secs(3);
        while !self.s.worker_finished() && Instant::now() < deadline {
            if self.s.shutdown_id.is_none() {
                self.s.shutdown();
            }
            self.pump();
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn service_backend_factory_calls_and_cleanup_share_worker_thread() {
    let mut h = Harness::new();
    h.s.poll(PollKind::Peaks);
    let cid = h.s.request(Op::Volume(0.8), "a");
    assert!(h.until(|h| h.done(cid)));
    h.s.shutdown();
    assert!(h.until(|h| h.shutdown_results() == [true]));
    let d = lock(&h.data);
    assert!(d.closed);
    let created = d.created.unwrap();
    assert_ne!(created, thread::current().id());
    assert!(d.calls.iter().all(|(_, tid)| *tid == created));
    assert!(d.calls.iter().any(|(op, _)| *op == "close"));
}

#[test]
fn service_blocked_worker_leaves_gui_running_and_late_result_is_kept() {
    let mut h = Harness::new();
    let gate = h.gate_capture();
    let cid = h.s.request(Op::Mute(true), "b");
    // ワーカーが止まっていても、GUI の pump はすぐ戻る(Python 版の「心拍が打ち続ける」の代わり)。
    let start = Instant::now();
    let mut slowest = Duration::ZERO;
    while !h.has(cid, CommandStatus::Pending) && start.elapsed() < Duration::from_secs(3) {
        let t = Instant::now();
        h.pump();
        slowest = slowest.max(t.elapsed());
        thread::sleep(Duration::from_millis(5));
    }
    assert!(h.has(cid, CommandStatus::Pending));
    assert!(slowest < Duration::from_millis(50), "pump took {slowest:?}");
    assert!(h.s.pending.contains_key(&cid));
    assert!(!lock(&h.data).rec("b:1").unwrap().muted);
    gate.open();
    assert!(h.until(|h| h.done(cid)));
    assert!(h.events.contains(&AudioEvent::Command {
        id: cid,
        status: CommandStatus::Done,
        error: String::new()
    }));
    assert!(lock(&h.data).rec("b:1").unwrap().muted);
}

#[test]
fn service_expired_queued_write_is_not_executed() {
    let mut h = Harness::new();
    let gate = h.gate_capture();
    h.s.poll(PollKind::State);
    assert!(h.until(|_| gate.entered()));
    let cid = h.s.request(Op::Mute(true), "b");
    assert!(h.until(|h| h.has(cid, CommandStatus::Pending)));
    gate.open();
    assert!(h.until(|h| h.done(cid)));
    assert!(!lock(&h.data).rec("b:1").unwrap().muted);
    assert!(h.has(cid, CommandStatus::Failed));
}

#[test]
fn service_poll_requests_do_not_accumulate() {
    let mut h = Harness::new();
    let gate = h.gate_capture();
    h.s.poll(PollKind::State);
    assert!(h.until(|_| gate.entered()));
    for _ in 0..100 {
        h.s.poll(PollKind::State);
        h.s.poll(PollKind::Peaks);
    }
    assert!(h.s.pending.len() <= 2, "{}", h.s.pending.len());
    assert!(h.queued_ops().len() <= 1);
}

#[test]
fn service_volume_coalescing_preserves_mute_barrier() {
    let mut h = Harness::new();
    let gate = h.gate_capture();
    h.s.poll(PollKind::State);
    assert!(h.until(|_| gate.entered()));
    let first = h.s.request(Op::Volume(0.2), "a");
    let second = h.s.request(Op::Volume(0.3), "a");
    h.s.request(Op::Mute(true), "b");
    let third = h.s.request(Op::Volume(0.4), "a");
    let fourth = h.s.request(Op::Volume(0.5), "a");
    assert_eq!(
        h.queued_ops(),
        [Op::Volume(0.3), Op::Mute(true), Op::Volume(0.5)]
    );
    assert!(h.until(|h| h.count(CommandStatus::Superseded) == 2));
    gate.open();
    assert!(h.until(|h| h.done(fourth)));
    assert!(h.has(first, CommandStatus::Superseded));
    assert!(h.has(third, CommandStatus::Superseded));
    assert!(h.done(second));
    assert_eq!(lock(&h.data).rec("a:1").unwrap().volume, 0.5);
}

#[test]
fn service_read_failure_keeps_cache_and_is_not_hidden_by_peak_success() {
    let mut h = Harness::new();
    let previous = h.s.apps().to_vec();
    lock(&h.data).capture_error = true;
    h.s.poll(PollKind::State);
    assert!(h.until(|h| !h.s.error().is_empty()));
    h.s.poll(PollKind::Peaks);
    assert!(h.until(|h| !h.s.polls.contains(&PollKind::Peaks)));
    assert_eq!(h.s.apps(), previous.as_slice());
    assert!(!h.s.error().is_empty());
}

#[test]
fn service_partial_write_reports_failure_and_actual_result() {
    let mut h = Harness::new();
    lock(&h.data).add("a:2", "a", 0.4);
    h.s.poll(PollKind::State);
    assert!(h.until(|h| h.s.frame().sessions.iter().filter(|s| s.key == "a").count() == 2));
    lock(&h.data).fail.insert("a:2".to_owned());
    let cid = h.s.request(Op::Volume(0.9), "a");
    assert!(h.until(|h| h.done(cid)));
    assert!(h.has(cid, CommandStatus::Failed));
    let a = h.s.apps().iter().find(|a| a.key == "a").unwrap();
    assert_eq!(a.volume, 0.9); // 読み直した本当の値(書けた a:1 の 0.9 が最大)
}

#[test]
fn service_command_readback_failure_is_not_success() {
    let mut h = Harness::new();
    lock(&h.data).capture_error_after_volume = true;
    let cid = h.s.request(Op::Volume(0.8), "a");
    assert!(h.until(|h| h.done(cid)));
    assert!(h.has(cid, CommandStatus::Failed));
}

#[test]
fn service_shutdown_refused_by_full_queue_can_be_requested_again() {
    // 回帰(12/05): 満杯のキューで断られた終了を、あとで頼み直せる。直す前は shutdown_id が残って頼み直せなかった。
    let mut h = Harness::new();
    let gate = h.gate_capture();
    h.s.poll(PollKind::State);
    assert!(h.until(|_| gate.entered()));
    for _ in 0..QUEUE_LIMIT {
        h.s.request(Op::Mute(true), "a");
    }
    h.s.shutdown();
    assert!(h.until(|h| h.shutdown_results() == [false]));
    assert_eq!(h.s.shutdown_id, None);
    gate.open();
    assert!(h.until(|h| h.queued_ops().is_empty()));
    h.s.shutdown();
    assert!(h.until(|h| h.shutdown_results() == [false, true]));
}

#[test]
fn service_queue_is_bounded_and_overflow_is_explicit_failure() {
    let mut h = Harness::new();
    let gate = h.gate_capture();
    h.s.poll(PollKind::State);
    assert!(h.until(|_| gate.entered()));
    for _ in 0..QUEUE_LIMIT + 3 {
        h.s.request(Op::Mute(true), "a");
    }
    assert!(h.queued_ops().len() <= QUEUE_LIMIT);
    assert!(h.until(|h| h.events.iter().any(|e| matches!(
        e,
        AudioEvent::Command { status: CommandStatus::Failed, error, .. } if error.contains("混み")
    ))));
}

#[test]
fn service_backend_startup_failure_is_reported_without_infinite_pending() {
    let factory: Factory = Box::new(|| Err("start".to_owned()));
    let mut s = AudioService::new(factory, COMMAND_TIMEOUT, || {});
    s.start().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !s.is_unavailable() && Instant::now() < deadline {
        s.pump();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(s.is_unavailable());
    assert!(!s.error().is_empty());
    assert!(!s.is_ready());
    assert!(s.pending.is_empty());
    s.shutdown();
    // 一度も操作していない起動失敗なら、終わってよい。
    assert_eq!(s.pump(), [AudioEvent::ShutdownFinished(true)]);
}

#[test]
fn service_slow_com_cleanup_is_still_pending_until_it_finishes() {
    let mut h = Harness::new();
    let gate = Arc::new(Gate::default());
    lock(&h.data).close_gate = Some(Arc::clone(&gate));
    h.s.shutdown();
    assert!(h.until(|h| h.events.contains(&AudioEvent::ShutdownPending)));
    assert!(h.shutdown_results().is_empty());
    let id = h.s.shutdown_id.expect("shutdown id kept while cleaning up");
    assert!(h.s.pending.contains_key(&id));
    gate.open();
    assert!(h.until(|h| h.shutdown_results() == [true]));
}

#[test]
fn service_cleanup_failure_is_reported_instead_of_success() {
    let mut h = Harness::new();
    lock(&h.data).close_error = true;
    h.s.shutdown();
    assert!(h.until(|h| h.shutdown_results() == [false]));
    assert!(h.s.is_unavailable());
    assert!(!h.s.error().is_empty());
}

#[test]
fn service_notify_is_called_from_worker_for_each_result() {
    // 1a で新しく書いた決まり: 結果を積んだら合図を送る(GUI はそれを受けて pump する)。
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&count);
    let data = Arc::new(Mutex::new(Data::new()));
    let for_worker = Arc::clone(&data);
    let factory: Factory =
        Box::new(move || Ok(Box::new(TestBackend(for_worker)) as Box<dyn Backend>));
    let mut s = AudioService::new(factory, COMMAND_TIMEOUT, move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    s.start().unwrap(); // 取得を2つ(状態・機器)頼む
    let deadline = Instant::now() + Duration::from_secs(3);
    while count.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(count.load(Ordering::SeqCst), 2);
    s.pump();
    assert!(s.is_ready());
    s.shutdown();
    while !s.worker_finished() && Instant::now() < deadline {
        s.pump();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(s.worker_finished());
}

// ---- 段階2a: 全体の音量と出力先 ----

// test_audio_worker.ServiceTest.test_device_switch_refreshes_master_and_device_flags
#[test]
fn service_device_switch_refreshes_master_and_device_flags() {
    let mut h = Harness::new();
    let id = h.s.request(Op::Device("dev-b".to_owned()), MASTER_KEY);
    assert!(h.until(|h| h.done(id)));
    assert!(h.has(id, CommandStatus::Done));
    assert_eq!(h.s.master().unwrap().device_id, "dev-b");
    let defaults: Vec<_> =
        h.s.devices()
            .iter()
            .filter(|d| d.is_default)
            .map(|d| d.id.as_str())
            .collect();
    assert_eq!(defaults, ["dev-b"]);
}

// test_audio_worker.ServiceTest.test_device_read_failure_does_not_replace_devices_with_empty
#[test]
fn service_device_read_failure_does_not_replace_devices_with_empty() {
    let mut h = Harness::new();
    let before = h.s.devices().to_vec();
    lock(&h.data).devices_error = true;
    h.s.poll(PollKind::Devices);
    assert!(h.until(|h| !h.s.error().is_empty()));
    assert_eq!(h.s.devices(), before.as_slice());
}

#[test]
fn engine_master_writes_go_to_the_endpoint_not_to_sessions() {
    // 全体の音量は、行のセッションの確かめを通らずに、要求を作ったときの出力先へ書く。
    let (mut e, data) = engine();
    let req = request(&data, Op::Volume(0.9), MASTER_KEY);
    assert_eq!(e.execute(&req), Ok(true));
    let mute = request(&data, Op::Mute(true), MASTER_KEY);
    assert_eq!(e.execute(&mute), Ok(true));
    {
        let d = lock(&data);
        assert_eq!(
            d.master_writes,
            [MasterWrite::Volume(0.9), MasterWrite::Mute(true)]
        );
        assert!(d.sessions.iter().all(|(_, r)| !r.muted || r.key == "c")); // アプリには効かない
        assert!(d.mute_writes.is_empty());
    }
    // 出力先が替わった後に、前の出力先へ頼んだ全体の音量は書かない。
    lock(&data).endpoint = "dev-b".to_owned();
    assert_eq!(
        e.execute(&req),
        Err(ExecError::Rejected(ERR_ENDPOINT_CHANGED.to_owned()))
    );
    assert_eq!(lock(&data).master_writes.len(), 2);
}

#[test]
fn service_poll_after_now_takes_one_more_state_when_one_is_running() {
    // 11/21 査読 R3: 走っている取得は「今より前」の値を返しうる。終わったあとに、もう1回だけ取る。
    let mut h = Harness::new();
    let gate = h.gate_capture();
    h.s.poll(PollKind::State);
    assert!(h.until(|_| gate.entered()));
    let threshold = h.s.poll_after_now(PollKind::State);
    let threshold2 = h.s.poll_after_now(PollKind::State); // 重ねて頼んでも、もう1回だけ
    assert_eq!(threshold, threshold2);
    gate.open();
    assert!(h.until(|h| h.s.frame_request() > threshold));
    let captures = |h: &Harness| {
        lock(&h.data)
            .calls
            .iter()
            .filter(|(c, _)| *c == "capture")
            .count()
    };
    let settled = captures(&h);
    thread::sleep(Duration::from_millis(50));
    h.pump();
    assert_eq!(captures(&h), settled);
    // 走っていなければ、すぐ1回頼む。
    let t = h.s.poll_after_now(PollKind::Devices);
    assert!(h.s.polls.contains(&PollKind::Devices));
    assert!(h.until(|h| h.s.polls.is_empty()));
    assert_eq!(t + 1, h.s.last_id);
}

// ---- PaneAsyncTest(本物の AudioService と偽の backend に、ペインの状態機械をつなぐ。段階1a-4)----
//
// Python 版はペインの窓ごと作って QTimer で待つ。Rust 版のペインは時間を引数で受けるので、
// ペインの時計(`clock`)はテストが進め、ワーカーとの往復だけ本当の時間で待つ。
// ソロ・出力先の部分は段階2で足す。

use crate::pane::{Mode, OpKind, Pane, WAITING_NOTE};

struct PaneHarness {
    h: Harness,
    pane: Pane,
    /// ペインの時計。
    clock: Instant,
}

impl PaneHarness {
    /// Python 版の make_pane: 開いて固定し、開いた直後の取り直しが済むまで待つ。
    fn new() -> Self {
        Self::with(Harness::new())
    }

    fn with(h: Harness) -> Self {
        let mut p = Self::open_raw(h);
        assert!(p.until(|p| p.h.s.polls.is_empty()));
        p
    }

    /// 開いて固定し、滑り込みを終える。届いた結果はまだ受け取らない(開いた瞬間の並びを確かめられる)。
    fn open_raw(h: Harness) -> Self {
        Self::open_raw_with(h, |_, _| {})
    }

    /// 開く前に、ペインの用意(タブの一覧など)をしてから開く。開いた直後の取り直しは待つ。
    fn new_with(h: Harness, setup: impl FnOnce(&mut Pane, Instant)) -> Self {
        let mut p = Self::open_raw_with(h, setup);
        assert!(p.until(|p| p.h.s.polls.is_empty()));
        p
    }

    fn open_raw_with(mut h: Harness, setup: impl FnOnce(&mut Pane, Instant)) -> Self {
        let clock = Instant::now();
        let mut pane = Pane::new();
        setup(&mut pane, clock);
        pane.open(Mode::Key, &mut h.s, clock);
        pane.set_pinned(true);
        let clock = clock + Duration::from_millis(250);
        pane.tick(clock, true, &mut h.s); // 滑り込みを終える(pump はしない)
        PaneHarness { h, pane, clock }
    }

    /// 閉じて(固定を外して)、滑り出しを終える。
    fn close(&mut self) {
        self.pane.set_pinned(false);
        self.pane.close(self.clock);
        self.advance(200);
        assert!(!self.pane.is_visible());
    }

    /// 開き直して固定する(開いた直後の取り直しは待たない)。
    fn reopen(&mut self) {
        self.pane.open(Mode::Key, &mut self.h.s, self.clock);
        self.pane.set_pinned(true);
        self.clock += Duration::from_millis(250);
        self.pane.tick(self.clock, true, &mut self.h.s);
    }

    /// 状態を取り直して、届くまで待つ(Python 版の pane.refresh() + 待ち)。
    fn refresh(&mut self) {
        let threshold = self.h.s.poll_after_now(PollKind::State);
        assert!(self.until(|p| p.h.s.frame_request() > threshold && p.h.s.polls.is_empty()));
    }

    fn silent(&self, key: &str) -> bool {
        self.row(key).silent
    }

    fn device_keys(&self) -> Vec<String> {
        self.pane
            .rows
            .iter()
            .filter(|r| r.is_device() && r.key != crate::pane::SOUND_SETTINGS_KEY)
            .map(|r| r.key.clone())
            .collect()
    }

    /// GUI のメッセージループの代わり: 届いた結果をペインへ渡し、ペインの時計で tick する。
    fn step(&mut self) {
        self.h.s.tick_background(Instant::now()); // 本番の 50ms のタイマーと同じ(段階2c)
        for event in self.h.s.pump() {
            match &event {
                AudioEvent::Changed => {
                    self.pane.audio_changed(&mut self.h.s);
                }
                AudioEvent::Command { id, status, error } => {
                    self.pane
                        .command_result(*id, *status, error, &mut self.h.s, self.clock);
                }
                _ => {}
            }
            self.h.events.push(event);
        }
        self.pane.tick(self.clock, true, &mut self.h.s);
    }

    /// ペインの時計だけを進める(ワーカーは待たない)。
    fn advance(&mut self, ms: u64) {
        self.clock += Duration::from_millis(ms);
        self.step();
    }

    /// 本当の時間で待つ(ペインの時計も同じだけ進める)。最長 3 秒。
    fn until(&mut self, cond: impl Fn(&Self) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let before = Instant::now();
            self.step();
            if cond(self) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
            self.clock += before.elapsed();
        }
    }

    fn row(&self, key: &str) -> &crate::pane::PaneRow {
        self.pane.rows.iter().find(|r| r.key == key).unwrap()
    }

    fn index(&self, key: &str) -> usize {
        self.pane.rows.iter().position(|r| r.key == key).unwrap()
    }

    fn note(&self, key: &str) -> Option<String> {
        self.row(key).note.as_ref().map(|n| n.text.clone())
    }

    fn mute(&mut self, key: &str) {
        let i = self.index(key);
        self.pane.click_mute(i, &mut self.h.s, self.clock);
    }
}

#[test]
fn pane_async_gui_open_volume_mute_solo_and_device_results() {
    // 1a の分: 開く・ミュート・音量。2a の分: 出力先。ソロは段階2b。
    let mut p = PaneHarness::new();
    p.mute("b");
    assert!(!p.row("b").muted); // 結果が来るまで成功表示にしない
    assert!(p.until(|p| p.row("b").muted));
    assert!(lock(&p.h.data).rec("b:1").unwrap().muted);
    let a = p.index("a");
    p.pane.drag_start(a, 80, &mut p.h.s, p.clock);
    p.pane.drag_end();
    assert!(p.until(|p| !p.pane.has_waiting()));
    assert_eq!(p.row("a").volume, 80);
    assert_eq!(lock(&p.h.data).rec("a:1").unwrap().volume, 0.8);
    p.pane.toggle_devices();
    let b = p.index("dev:dev-b");
    p.pane.choose_device(b, &mut p.h.s, p.clock);
    assert!(p.until(|p| p.h.s.master().is_some_and(|m| m.device_id == "dev-b")));
    assert!(p.until(|p| p.row(MASTER_KEY).name == "output dev-b"));
}

#[test]
fn pane_async_fast_audio_result_never_flashes_waiting_note() {
    let mut p = PaneHarness::new();
    p.mute("b");
    assert_eq!(p.note("b"), None);
    assert!(p.until(|p| !p.pane.has_waiting()));
    p.advance(crate::pane::PENDING_NOTE_DELAY.as_millis() as u64 + 50);
    assert_eq!(p.note("b"), None);
}

#[test]
fn pane_async_waiting_note_appears_after_200ms_only_for_latest_request() {
    let mut p = PaneHarness::new();
    let gate = p.h.gate_capture();
    p.mute("b");
    let first = p.pane.waiting_id(OpKind::Mute, "b").unwrap();
    // 最初の命令を実行中にして、後続のまとめで消されないようにする
    assert!(p.until(|_| gate.entered()));
    // ここから先はペインの時計だけで進める(本当の時間は数 ms しか経たないので、期限超過は起きない)
    let t0 = p.clock;
    p.clock = t0 + Duration::from_millis(100);
    p.mute("b");
    let latest = p.pane.waiting_id(OpKind::Mute, "b").unwrap();
    assert_ne!(first, latest);
    assert_eq!(p.note("b"), None);
    p.clock = t0 + Duration::from_millis(220); // 古いほうの 200ms は過ぎたが、新しいほうはまだ
    p.step();
    assert_eq!(p.note("b"), None);
    p.clock = t0 + Duration::from_millis(340);
    p.step();
    assert_eq!(
        p.row("b").note.as_ref().unwrap().owner(),
        (OpKind::Mute, latest)
    );
    assert_eq!(p.note("b").as_deref(), Some(WAITING_NOTE));
    gate.open();
    assert!(p.until(|p| !p.pane.has_waiting()));
    assert_eq!(p.note("b"), None);
}

#[test]
fn pane_async_audio_failure_is_shown_without_waiting_for_timer() {
    let mut p = PaneHarness::new();
    lock(&p.h.data).fail.insert("b:1".to_owned());
    let t0 = p.clock;
    p.mute("b");
    // ペインの時計は止めたまま、結果だけを待つ(200ms の時計を待たずに出る)
    let deadline = Instant::now() + Duration::from_secs(3);
    while p.pane.has_waiting() && Instant::now() < deadline {
        p.clock = t0;
        p.step();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!p.pane.has_waiting());
    let note = p.note("b").unwrap();
    assert!(!note.is_empty());
    assert_ne!(note, WAITING_NOTE);
}

#[test]
fn pane_async_gui_volume_keeps_latest_input_while_result_is_pending() {
    let mut p = PaneHarness::new();
    let gate = p.h.gate_capture();
    let a = p.index("a");
    let before = Instant::now();
    p.pane.drag_start(a, 80, &mut p.h.s, p.clock);
    p.pane.drag_end();
    assert!(before.elapsed() < Duration::from_millis(150)); // ワーカーを待たない
    let apps = p.h.s.apps().to_vec();
    p.pane.apply_apps(&apps); // 古い値の取り直しが届いても
    assert_eq!(p.row("a").volume, 80);
    assert!(p.until(|p| !p.h.s.late.is_empty())); // 期限を過ぎても
    assert_eq!(p.row("a").volume, 80);
    gate.open();
    assert!(p.until(|p| !p.pane.has_waiting()));
    assert_eq!(p.row("a").volume, 80);
    assert_eq!(lock(&p.h.data).rec("a:1").unwrap().volume, 0.8);
}

#[test]
fn pane_async_repeated_mute_keys_preserve_toggle_order_while_pending() {
    let mut p = PaneHarness::new();
    let gate = p.h.gate_capture();
    p.mute("b");
    assert!(p.until(|_| gate.entered()));
    p.mute("b");
    gate.open();
    assert!(p.until(|p| !p.pane.has_waiting()));
    let d = lock(&p.h.data);
    assert!(!d.sessions.iter().find(|(t, _)| t == "b:1").unwrap().1.muted);
    let writes: Vec<bool> = d
        .mute_writes
        .iter()
        .filter(|(t, _)| t == "b:1")
        .map(|(_, v)| *v)
        .collect();
    assert_eq!(writes, [true, false]);
}

#[test]
fn pane_async_hidden_pane_never_reopens_on_background_result() {
    let mut p = PaneHarness::new();
    p.pane.close(p.clock);
    p.advance(250);
    assert!(!p.pane.is_visible());
    lock(&p.h.data).rec("b:1").unwrap().muted = true;
    p.h.s.poll(PollKind::State);
    let mut effects = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !p.h.s.apps().iter().any(|a| a.key == "b" && a.muted) {
        for event in p.h.s.pump() {
            if event == AudioEvent::Changed {
                effects.extend(p.pane.audio_changed(&mut p.h.s));
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(p.h.s.apps().iter().any(|a| a.key == "b" && a.muted));
    assert!(!p.pane.is_visible());
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, crate::pane::Effect::Show(_)))
    );
}

#[test]
fn pane_async_cold_loading_failure_and_real_no_device_are_distinct() {
    let gate = Arc::new(Gate::default());
    let data = Arc::new(Mutex::new(Data::new()));
    lock(&data).capture_gate = Some(Arc::clone(&gate));
    let for_worker = Arc::clone(&data);
    let factory: Factory =
        Box::new(move || Ok(Box::new(TestBackend(for_worker)) as Box<dyn Backend>));
    let mut h = Harness {
        s: AudioService::new(factory, COMMAND_TIMEOUT, || {}),
        data,
        events: Vec::new(),
    };
    h.s.start().unwrap();
    let clock = Instant::now();
    let mut pane = Pane::new();
    pane.open(Mode::Key, &mut h.s, clock);
    assert!(pane.status.contains("取得中"));
    assert!(!h.s.is_ready());
    assert!(h.until(|_| gate.entered()));
    lock(&h.data).endpoint = String::new(); // 本当に出力機器が無い
    gate.open();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !h.s.is_ready() && Instant::now() < deadline {
        for event in h.s.pump() {
            if event == AudioEvent::Changed {
                pane.audio_changed(&mut h.s);
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(h.s.is_ready());
    assert!(
        pane.status.contains("出力機器がありません"),
        "{}",
        pane.status
    );
}

// ---- 段階2a: test_open_regroup の RegroupTest・DeviceListOnOpenTest・GoneRowTest ----
//
// Python 版は ExpiringBackend(止まっているアプリを選べる)を使う。Rust 版は Data.inactive で同じ形にする。

/// 閉じている間に a が鳴り始める。背景の取得は無いので、手元の値は古いまま(Python 版の stale_open)。
fn stale() -> Harness {
    let mut h = Harness::new();
    lock(&h.data).inactive.insert("a".to_owned());
    let id = h.s.request(Op::Volume(0.7), "c"); // 一度取り直させて、a を止まった状態で覚えさせる
    assert!(h.until(|h| h.has(id, CommandStatus::Done)));
    assert!(!h.s.apps().iter().find(|a| a.key == "a").unwrap().active);
    lock(&h.data).inactive.remove("a");
    h
}

// test_open_regroup.RegroupTest.test_first_fresh_state_regroups_once
#[test]
fn regroup_first_fresh_state_regroups_once() {
    let mut p = PaneHarness::open_raw(stale());
    assert!(p.silent("a")); // 開いた瞬間は古い並び
    assert!(p.until(|p| !p.silent("a")));
    assert!(!p.pane.regroup_pending());
    // 開いている間は、そのあと止まっても組を動かさない(SPEC §4)
    lock(&p.h.data).inactive.insert("a".to_owned());
    p.refresh();
    assert!(!p.silent("a"));
}

// test_open_regroup.RegroupTest.test_same_groups_do_not_rebuild
#[test]
fn regroup_same_groups_do_not_rebuild() {
    // Python 版は行の物が同じかを見る。Rust 版は、作り直すと畳まれる出力先の一覧で見る。
    let mut p = PaneHarness::open_raw(Harness::new());
    p.pane.toggle_devices();
    assert!(p.until(|p| !p.pane.regroup_pending()));
    assert!(p.pane.devices_open);
    assert!(!p.pane.is_hidden(p.index("dev:dev-b")));
}

// test_open_regroup.RegroupTest.test_selection_is_kept_on_regroup
#[test]
fn regroup_selection_is_kept_on_regroup() {
    let mut p = PaneHarness::open_raw(stale());
    p.pane.sel = p.index("b");
    assert!(p.until(|p| !p.silent("a")));
    assert_eq!(p.pane.rows[p.pane.sel].key, "b");
}

// test_open_regroup.RegroupTest.test_result_captured_before_open_does_not_use_up_the_regroup
#[test]
fn regroup_result_captured_before_open_does_not_use_up_the_regroup() {
    // R3(11/21 査読): 開く前に値を取り終えた取得が、開いた後に届く場合
    let mut h = stale();
    lock(&h.data).inactive.insert("a".to_owned());
    let gate = Arc::new(Gate::default());
    lock(&h.data).capture_late_gate = Some(Arc::clone(&gate));
    h.s.poll(PollKind::State);
    assert!(h.until(|_| gate.entered()));
    lock(&h.data).inactive.remove("a"); // 取り終えた後に鳴り始める
    let mut p = PaneHarness::open_raw(h);
    gate.open();
    // ペインの時計を止めたまま待つ: 1秒ごとの取り直しには頼らず、開いたときに頼んだ「今より後」の取得で見直す。
    // (時計を進めると、1秒ごとの取り直しが代わりに見直してしまい、R3 の直しが無くても通ってしまった。)
    let deadline = Instant::now() + Duration::from_secs(3);
    while p.pane.regroup_pending() && Instant::now() < deadline {
        p.step();
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!p.pane.regroup_pending());
    assert!(!p.silent("a"));
}

fn earbuds() -> Device {
    Device {
        id: "dev-bt".to_owned(),
        name: "Earbuds".to_owned(),
        is_default: false,
    }
}

// test_open_regroup.DeviceListOnOpenTest.test_device_connected_while_closed_appears_after_open
#[test]
fn device_list_on_open_connected_while_closed_appears_after_open() {
    // 11/25 ユーザー報告: 起動後に Bluetooth イヤホンがつながっても、既定の出力先が変わらないと一覧に出なかった。
    let mut p = PaneHarness::new();
    p.close();
    lock(&p.h.data).extra_devices.push(earbuds()); // 閉じている間につながる。既定は dev-a のまま
    p.reopen();
    assert!(p.until(|p| p.device_keys().contains(&"dev:dev-bt".to_owned())));
    assert_eq!(p.h.s.master().unwrap().device_id, "dev-a");
}

// test_open_regroup.DeviceListOnOpenTest.test_device_rows_follow_while_list_is_open
#[test]
fn device_list_on_open_rows_follow_while_list_is_open() {
    let mut p = PaneHarness::new();
    p.pane.toggle_devices();
    lock(&p.h.data).extra_devices.push(earbuds());
    p.close();
    p.reopen();
    p.pane.toggle_devices();
    assert!(p.until(|p| p.device_keys().contains(&"dev:dev-bt".to_owned())));
    assert!(!p.pane.is_hidden(p.index("dev:dev-bt")));
}

// test_open_regroup.DeviceListOnOpenTest.test_device_removed_while_closed_disappears_after_open
#[test]
fn device_list_on_open_removed_while_closed_disappears_after_open() {
    let mut h = Harness::new();
    lock(&h.data).extra_devices.push(earbuds());
    h.s.poll(PollKind::Devices);
    assert!(h.until(|h| h.s.devices().len() == 3));
    let mut p = PaneHarness::with(h);
    assert!(p.until(|p| p.device_keys().contains(&"dev:dev-bt".to_owned())));
    p.close();
    lock(&p.h.data).extra_devices.clear();
    p.reopen();
    assert!(p.until(|p| !p.device_keys().contains(&"dev:dev-bt".to_owned())));
}

// test_open_regroup.GoneRowTest.test_gone_row_says_so_and_keeps_volume
#[test]
fn gone_row_says_so_and_keeps_volume() {
    let mut p = PaneHarness::new();
    assert!(p.until(|p| !p.pane.regroup_pending()));
    lock(&p.h.data).remove("b:1");
    p.refresh();
    assert!(p.row("b").gone);
    assert_eq!(p.row("b").badge(), Some(crate::pane_view::GONE_BADGE));
    assert_eq!(p.row("b").volume, 60); // 0 に見せない
    lock(&p.h.data).add("b:1", "b", 0.6);
    p.refresh();
    assert!(!p.row("b").gone);
    assert_eq!(p.row("b").badge(), None);
}

// test_open_regroup.GoneRowTest.test_gone_row_in_quiet_group
#[test]
fn gone_row_in_quiet_group() {
    let h = Harness::new();
    lock(&h.data).inactive.insert("c".to_owned());
    let mut p = PaneHarness::with(h);
    assert!(p.until(|p| !p.pane.regroup_pending()));
    assert!(p.silent("c"));
    lock(&p.h.data).remove("c:1");
    p.refresh();
    assert_eq!(p.row("c").badge(), Some(crate::pane_view::GONE_BADGE));
    {
        let mut d = lock(&p.h.data);
        d.add("c:1", "c", 0.7);
        d.rec("c:1").unwrap().muted = true;
    }
    p.refresh();
    assert_eq!(p.row("c").badge(), None);
}

// ---- 段階2b: EngineTest のソロの分(ワーカーのスレッドを使わず、同期で呼ぶ)----

fn muted(data: &Arc<Mutex<Data>>, token: &str) -> bool {
    lock(data).rec(token).unwrap().muted
}

fn solo(e: &mut AudioEngine, data: &Arc<Mutex<Data>>, key: &str) -> Result<bool, ExecError> {
    e.execute(&request(data, Op::Solo, key))
}

// test_audio_worker.EngineTest.test_solo_and_restore_preserve_original_mutes
#[test]
fn engine_solo_and_restore_preserve_original_mutes() {
    let (mut e, data) = engine();
    assert_eq!(solo(&mut e, &data, "a"), Ok(true));
    assert!(muted(&data, "b:1"));
    assert!(muted(&data, "system:1"));
    assert_eq!(e.restore(), Ok(true));
    assert!(!muted(&data, "b:1"));
    assert!(muted(&data, "c:1")); // もともとミュート
    assert_eq!(e.solo_key, None);
}

// test_audio_worker.EngineTest.test_muted_solo_target_is_restored_to_muted
#[test]
fn engine_muted_solo_target_is_restored_to_muted() {
    let (mut e, data) = engine();
    assert_eq!(solo(&mut e, &data, "c"), Ok(true));
    assert!(!muted(&data, "c:1"));
    assert_eq!(e.restore(), Ok(true));
    assert!(muted(&data, "c:1"));
}

// test_audio_worker.EngineTest.test_solo_switch_reads_after_restoring_previous_solo
#[test]
fn engine_solo_switch_reads_after_restoring_previous_solo() {
    let (mut e, data) = engine();
    solo(&mut e, &data, "a").unwrap();
    assert_eq!(solo(&mut e, &data, "b"), Ok(true));
    assert!(muted(&data, "a:1"));
    assert!(!muted(&data, "b:1"));
    assert_eq!(e.restore(), Ok(true));
    assert!(!muted(&data, "a:1"));
    assert!(!muted(&data, "b:1"));
}

// test_audio_worker.EngineTest.test_external_unmute_is_not_overwritten
#[test]
fn engine_external_unmute_is_not_overwritten() {
    let (mut e, data) = engine();
    solo(&mut e, &data, "a").unwrap();
    {
        let mut d = lock(&data);
        d.rec("b:1").unwrap().muted = false; // ソロ中にほかで解除された
        d.mute_writes.clear();
    }
    assert_eq!(e.restore(), Ok(true));
    assert!(!muted(&data, "b:1"));
    assert_eq!(lock(&data).mute_writes, [("system:1".to_owned(), false)]);
}

// test_audio_worker.EngineTest.test_new_session_after_request_is_not_solo_muted
#[test]
fn engine_new_session_after_request_is_not_solo_muted() {
    let (mut e, data) = engine();
    let req = request(&data, Op::Solo, "a");
    lock(&data).add("new:1", "new", 0.4);
    assert_eq!(e.execute(&req), Ok(true));
    assert!(!muted(&data, "new:1"));
}

// test_audio_worker.EngineTest.test_output_change_rejects_old_master_command
#[test]
fn engine_output_change_rejects_old_master_command() {
    let (mut e, data) = engine();
    let req = request(&data, Op::Volume(0.9), MASTER_KEY);
    lock(&data).endpoint = "dev-b".to_owned();
    assert!(matches!(e.execute(&req), Err(ExecError::Rejected(_))));
    assert!(!lock(&data).calls.iter().any(|(c, _)| *c == "master"));
}

// test_audio_worker.EngineTest.test_partial_solo_failure_keeps_successful_ownership
#[test]
fn engine_partial_solo_failure_keeps_successful_ownership() {
    let (mut e, data) = engine();
    lock(&data).fail.insert("b:1".to_owned());
    assert_eq!(solo(&mut e, &data, "a"), Ok(false));
    assert!(e.undo.contains_key("system:1"));
    assert!(!e.undo.contains_key("b:1"));
    assert_eq!(e.restore(), Ok(true));
    assert!(!muted(&data, "system:1"));
}

// test_audio_worker.EngineTest.test_restore_failure_keeps_ownership_and_blocks_solo_switch
#[test]
fn engine_restore_failure_keeps_ownership_and_blocks_solo_switch() {
    let (mut e, data) = engine();
    solo(&mut e, &data, "a").unwrap();
    lock(&data).fail.insert("b:1".to_owned());
    assert_eq!(e.restore(), Ok(false));
    assert!(e.undo.contains_key("b:1"));
    assert_eq!(e.solo_key.as_deref(), Some("a"));
    assert_eq!(solo(&mut e, &data, "c"), Ok(false));
    assert_eq!(e.solo_key.as_deref(), Some("a"));
    lock(&data).fail.clear();
    assert_eq!(e.restore(), Ok(true));
}

// test_audio_worker.EngineTest.test_restore_log_separates_gone_from_confirmed
#[test]
fn engine_restore_log_separates_gone_from_confirmed() {
    // R5: 書いた後にセッションが消えたのは「元に戻せた」確認ではない。ログで分ける
    let (mut e, data) = engine();
    solo(&mut e, &data, "a").unwrap();
    e.take_log();
    lock(&data).vanish_on_write.insert("b:1".to_owned());
    assert_eq!(e.restore(), Ok(true));
    let lines: Vec<String> = e
        .take_log()
        .into_iter()
        .filter(|l| l.contains("solo restore write"))
        .collect();
    assert!(
        lines.iter().any(|l| l.contains("app=b result=gone")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("app=system result=confirmed")),
        "{lines:?}"
    );
    assert!(!lines.iter().any(|l| l.contains("ok=")), "{lines:?}");
}

// test_audio_worker.EngineTest.test_write_then_exception_retains_ownership
#[test]
fn engine_write_then_exception_retains_ownership() {
    let (mut e, data) = engine();
    lock(&data).raise_after.insert("b:1".to_owned());
    assert_eq!(solo(&mut e, &data, "a"), Ok(false));
    assert!(muted(&data, "b:1"));
    assert!(e.undo.contains_key("b:1"));
    assert_eq!(e.restore(), Ok(false));
    assert!(e.undo.contains_key("b:1"));
    lock(&data).raise_after.clear();
    assert_eq!(e.restore(), Ok(true));
    assert!(!muted(&data, "b:1"));
}

// test_audio_worker.EngineTest.test_unknown_read_never_erases_ownership
#[test]
fn engine_unknown_read_never_erases_ownership() {
    let (mut e, data) = engine();
    solo(&mut e, &data, "a").unwrap();
    lock(&data).read_fail.insert("b:1".to_owned());
    assert_eq!(e.restore(), Ok(false));
    assert!(e.undo.contains_key("b:1"));
}

// test_audio_worker.EngineTest.test_restore_old_endpoint_without_touching_replacement
#[test]
fn engine_restore_old_endpoint_without_touching_replacement() {
    let (mut e, data) = engine();
    solo(&mut e, &data, "a").unwrap();
    {
        let mut d = lock(&data);
        d.endpoint = "dev-b".to_owned();
        d.sessions.push((
            "b:new".to_owned(),
            Rec {
                key: "b".to_owned(),
                muted: true,
                volume: 0.3,
                endpoint: "dev-b".to_owned(),
            },
        ));
    }
    assert_eq!(e.restore(), Ok(true));
    assert!(!muted(&data, "b:1"));
    assert!(muted(&data, "b:new"));
}

// test_audio_worker.EngineTest.test_system_and_master_cannot_be_solo_targets
#[test]
fn engine_system_and_master_cannot_be_solo_targets() {
    let (mut e, data) = engine();
    for key in ["system", MASTER_KEY] {
        assert_eq!(
            solo(&mut e, &data, key),
            Err(ExecError::Rejected(ERR_NOT_SOLO.to_owned()))
        );
    }
    assert!(e.undo.is_empty());
}

// test_audio_worker.EngineTest.test_disappeared_owned_session_does_not_touch_same_name_replacement
#[test]
fn engine_disappeared_owned_session_does_not_touch_same_name_replacement() {
    let (mut e, data) = engine();
    solo(&mut e, &data, "a").unwrap();
    {
        let mut d = lock(&data);
        d.remove("b:1");
        d.add("b:2", "b", 0.5);
        d.rec("b:2").unwrap().muted = true;
    }
    assert_eq!(e.restore(), Ok(true));
    assert!(muted(&data, "b:2"));
}

// test_audio_worker.EngineTest.test_mixed_mute_sessions_in_solo_target_restore_individually
#[test]
fn engine_mixed_mute_sessions_in_solo_target_restore_individually() {
    let (mut e, data) = engine();
    {
        let mut d = lock(&data);
        d.add("a:2", "a", 0.4);
        d.rec("a:2").unwrap().muted = true;
    }
    assert_eq!(solo(&mut e, &data, "a"), Ok(true));
    assert!(!muted(&data, "a:1"));
    assert!(!muted(&data, "a:2"));
    assert_eq!(e.restore(), Ok(true));
    assert!(!muted(&data, "a:1"));
    assert!(muted(&data, "a:2"));
}

// ---- Python に無い確かめ(段階2b で書いた判断)----

#[test]
fn engine_same_key_solo_toggles_off_and_manual_mute_takes_ownership() {
    let (mut e, data) = engine();
    solo(&mut e, &data, "a").unwrap();
    assert_eq!(solo(&mut e, &data, "a"), Ok(true)); // 同じ行のソロ = 解く
    assert_eq!(e.solo_key, None);
    assert!(!muted(&data, "b:1"));
    // ソロ中に手で M を押した行は、使う人の意図。解除で戻さない
    solo(&mut e, &data, "a").unwrap();
    assert!(muted(&data, "b:1"));
    let unmute = request(&data, Op::Mute(false), "b");
    assert_eq!(e.execute(&unmute), Ok(true));
    let mute = request(&data, Op::Mute(true), "b");
    assert_eq!(e.execute(&mute), Ok(true));
    assert!(!e.undo.contains_key("b:1"));
    assert_eq!(e.restore(), Ok(true));
    assert!(muted(&data, "b:1"));
}

#[test]
fn engine_unsolo_without_solo_is_noop_even_if_capture_fails() {
    let (mut e, data) = engine();
    lock(&data).capture_error = true;
    assert_eq!(e.execute(&request_no_capture(Op::Unsolo)), Ok(true));
    assert!(lock(&data).mute_writes.is_empty());
    // 戻すものがあるのに読めなければ、解けたことにしない
    lock(&data).capture_error = false;
    solo(&mut e, &data, "a").unwrap();
    lock(&data).capture_error = true;
    assert!(matches!(
        e.execute(&request_no_capture(Op::Unsolo)),
        Err(ExecError::Unknown(_))
    ));
    assert_eq!(e.solo_key.as_deref(), Some("a"));
}

/// 取得しないで作る要求(解除・終了は出力先もセッションも見ない)。
fn request_no_capture(op: Op) -> AudioRequest {
    AudioRequest {
        id: 1,
        op,
        key: String::new(),
        endpoint: String::new(),
        targets: Vec::new(),
        deadline: Instant::now() + Duration::from_secs(10),
    }
}

// ---- 段階2b: ソロ(test_2_master_solo の SoloTest・SoloLookTest・SoloTabTest、test_open_regroup の DeviceSwitchTest など)----
mod solo;

// ---- 段階2c: 再起動したアプリへの引継ぎ(test_solo_reborn)----
mod reborn;

// ---- 段階2c: 同じ識別子・新しい寿命(test_endpoint_token_reuse)----
mod token_reuse;

// ---- 段階2d: ソロ中に出力先が替わった・戻った(test_solo_endpoint・test_endpoint_restore_durable)----
mod endpoint;

// ---- 段階2e: タブ単位の例外 ----
mod tab_solo;

// ---- 段階2f: 終了の後始末(ソロを解いてから終わる)----

// test_audio_worker.ServiceTest.test_shutdown_failure_keeps_worker_and_retry_restores
#[test]
fn service_shutdown_failure_keeps_worker_and_retry_restores() {
    let mut h = Harness::new();
    let id = h.s.request(Op::Solo, "a");
    assert!(h.until(|h| h.done(id)));
    lock(&h.data).fail.insert("b:1".to_owned());
    h.s.shutdown();
    assert!(h.until(|h| h.shutdown_results() == [false]));
    assert!(!h.s.worker_finished()); // ワーカーは生きている(頼み直せる)
    assert_eq!(h.s.solo_key(), Some("a"));
    lock(&h.data).fail.clear();
    h.s.shutdown();
    assert!(h.until(|h| h.shutdown_results() == [false, true]));
    assert!(!lock(&h.data).rec("b:1").unwrap().muted);
}

// test_audio_worker.ServiceTest.test_slow_shutdown_notifies_but_never_exits_before_restore
#[test]
fn service_slow_shutdown_notifies_but_never_exits_before_restore() {
    let mut h = Harness::new();
    let id = h.s.request(Op::Solo, "a");
    assert!(h.until(|h| h.done(id)));
    let gate = h.gate_capture(); // 後始末の最初の取得で止める(期限 150ms を過ぎさせる)
    h.s.shutdown();
    assert!(h.until(|h| h.events.contains(&AudioEvent::ShutdownPending)));
    assert!(h.shutdown_results().is_empty());
    assert!(lock(&h.data).rec("b:1").unwrap().muted);
    gate.open();
    assert!(h.until(|h| h.shutdown_results() == [true]));
    assert!(!lock(&h.data).rec("b:1").unwrap().muted);
}

// test_solo_reborn.RebornServiceTest.test_shutdown_warns_then_finishes_without_safe_flag
#[test]
fn service_shutdown_warns_then_finishes() {
    let mut h = Harness::new();
    {
        let mut d = lock(&h.data);
        d.rec("b:1").unwrap().key = r"c:\apps\helium\chrome.exe".to_owned();
        d.identifiers
            .insert("b:1".to_owned(), "browser-session".to_owned());
    }
    h.s.poll(PollKind::State);
    assert!(h.until(|h| h.s.polls.is_empty()));
    let id = h.s.request(Op::Solo, "a");
    assert!(h.until(|h| h.done(id)));
    lock(&h.data).remove("b:1"); // ソロ中にブラウザが終わった(再起動したら戻す予定が残る)
    h.s.shutdown();
    assert!(h.until(|h| h.shutdown_results() == [true]));
    // 警告は、終了の結果より前に届く
    let warn = h
        .events
        .iter()
        .position(|e| matches!(e, AudioEvent::ShutdownWarning(w) if w.contains("ミュートが残る")))
        .expect("warning");
    let fin = h
        .events
        .iter()
        .position(|e| *e == AudioEvent::ShutdownFinished(true))
        .unwrap();
    assert!(warn < fin);
    assert!(lock(&h.data).closed);
}
