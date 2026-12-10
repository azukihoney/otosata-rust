//! Python 版 `tests/test_endpoint_token_reuse.py` の TokenReuseTest(段階2c)。
//!
//! Windows の識別子は同じでも、セッションの寿命は新しい: 出力先を離れて(away)戻る(back)と、同じ
//! InstanceIdentifier のセッションが作り直される。Python 版は本物の `CoreAudioBackend` の列挙だけを偽物にした。
//! Rust 版は、本物の帳簿(`SessionBook`)に偽のセッション(`Node`)を載せた backend で確かめる
//! (列挙の COM の部分だけが偽物。token の決め方・Expired の記録・参照の捨て方は本物と同じ)。
//! タブの例外の分(`test_tab_guard_delays_inherited_restore`)は段階2e、Windows が切り替えたときの自動の解除
//! (`PaneReuseTest`)は段階2d で移す。

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::audio::{AppInfo, Master, SessionValue};
use crate::session_book::tests::Node;
use crate::session_book::{Entry, SessionBook};

const PLAYER: &str = r"c:\apps\mpv.exe";
const BROWSER: &str = r"c:\apps\helium\chrome.exe";

struct Inner {
    book: SessionBook<Node>,
    endpoint: String,
    nodes: HashMap<String, Vec<Node>>,
    /// 最初の dev-a のブラウザのセッション。
    old: Node,
}

/// 出力先を行き来する偽の backend(Python 版の SwitchingBackend)。テストも同じ中身を共有する。
#[derive(Clone)]
struct Switching(Rc<RefCell<Inner>>);

impl Switching {
    fn new() -> Self {
        let old = Node::new(20, false, None);
        let nodes = HashMap::from([(
            "dev-a".to_owned(),
            vec![Node::new(10, false, None), old.clone()],
        )]);
        Switching(Rc::new(RefCell::new(Inner {
            book: SessionBook::new(),
            endpoint: "dev-a".to_owned(),
            nodes,
            old,
        })))
    }

    fn away(&self) {
        let mut i = self.0.borrow_mut();
        for node in &i.nodes["dev-a"] {
            node.0.borrow_mut().state = 2;
        }
        i.endpoint = "dev-b".to_owned();
        i.nodes.insert(
            "dev-b".to_owned(),
            vec![Node::new(10, false, None), Node::new(20, false, None)],
        );
    }

    fn back(&self, muted: bool, identifier: Option<&str>, same_object: bool) -> Node {
        let mut i = self.0.borrow_mut();
        i.endpoint = "dev-a".to_owned();
        let node = if same_object {
            i.old.clone()
        } else {
            Node::new(20, muted, identifier)
        };
        {
            let mut s = node.0.borrow_mut();
            s.state = 1;
            s.muted = muted;
        }
        i.nodes.insert(
            "dev-a".to_owned(),
            vec![Node::new(10, false, None), node.clone()],
        );
        node
    }

    fn old(&self) -> Node {
        self.0.borrow().old.clone()
    }
}

impl Backend for Switching {
    /// 本物の `capture_inner` と同じ順: 覚えている参照の Expired を先に記録 → 列挙 → token を決める。
    fn capture(&mut self) -> Result<AudioFrame, String> {
        let mut guard = self.0.borrow_mut();
        let i = &mut *guard;
        i.book.probe_known();
        let endpoint = i.endpoint.clone();
        let mut complete = true;
        let mut values = Vec::new();
        for node in i.nodes.get(&endpoint).cloned().unwrap_or_default() {
            let (pid, state, muted, identifier) = {
                let s = node.0.borrow();
                (s.pid, s.state, s.muted, s.identifier.clone())
            };
            if state == 2 {
                continue; // Expired は並べない
            }
            let key = if pid == 10 { PLAYER } else { BROWSER };
            let instance = format!("{endpoint}\0inst|4%b{pid}");
            let entry = Entry {
                key: key.to_owned(),
                identifier: identifier.clone(),
                handle: node.clone(),
            };
            match i.book.remember(instance, entry) {
                Ok(token) => values.push(SessionValue {
                    token,
                    key: key.to_owned(),
                    muted,
                    identifier,
                }),
                Err(_) => complete = false, // 古い参照を確かめられない間は、別の参照で覆わない
            }
        }
        i.book.set_live(values.clone());
        let apps = values
            .iter()
            .map(|v| AppInfo {
                key: v.key.clone(),
                name: app_name(&v.key).to_owned(),
                exe: v.key.clone(),
                volume: 0.5,
                muted: v.muted,
                active: true,
                session_count: 1,
                is_system: false,
                ids: Default::default(),
            })
            .collect();
        Ok(AudioFrame {
            endpoint: endpoint.clone(),
            apps,
            master: Some(Master {
                device_id: endpoint.clone(),
                device_name: endpoint,
                volume: 0.5,
                muted: false,
            }),
            sessions: values,
            complete,
        })
    }

    fn session_value(&mut self, token: &str) -> Result<Option<SessionValue>, String> {
        self.0.borrow_mut().book.session_value(token)
    }

    fn set_session_volume(&mut self, token: &str, volume: f32) -> Result<bool, String> {
        self.0.borrow_mut().book.set_volume(token, volume)
    }

    fn set_session_mute(&mut self, token: &str, muted: bool) -> Result<bool, String> {
        self.0.borrow_mut().book.set_mute(token, muted)
    }

    fn read_devices(&mut self) -> Result<Vec<Device>, String> {
        Ok(Vec::new())
    }

    fn set_master(&mut self, _endpoint: &str, _write: MasterWrite) -> Result<bool, String> {
        Ok(false)
    }

    fn set_default_device(&mut self, _id: &str) -> Result<bool, String> {
        Ok(false)
    }

    fn peaks(&mut self) -> Result<(HashMap<String, f32>, f32), String> {
        Ok((HashMap::new(), 0.0))
    }

    fn release_unused(&mut self, owned: &HashSet<String>) {
        self.0.borrow_mut().book.release_unused(owned);
    }

    fn close(&mut self) -> Result<(), String> {
        self.0.borrow_mut().book.clear();
        Ok(())
    }
}

fn req(b: &mut Switching, op: Op, key: &str) -> AudioRequest {
    let frame = b.capture().unwrap();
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

struct T {
    b: Switching,
    e: AudioEngine,
    old_token: String,
}

/// Python 版の setUp: プレーヤーをソロにする(ブラウザが黙る)。
fn setup() -> T {
    let mut b = Switching::new();
    let mut e = AudioEngine::new(Box::new(b.clone()));
    assert_eq!(e.execute(&req(&mut b, Op::Solo, PLAYER)), Ok(true));
    let old_token =
        b.0.borrow()
            .book
            .live()
            .iter()
            .find(|s| s.key == BROWSER)
            .unwrap()
            .token
            .clone();
    T { b, e, old_token }
}

impl T {
    /// 出力先を離れる。古い出力先が列挙されない間に、Expired を確かめる。
    fn away(&mut self, release: bool) {
        self.b.away();
        self.e.capture().unwrap();
        if release {
            assert_eq!(self.e.restore(), Ok(true));
        }
    }

    fn browser_token(frame: &AudioFrame) -> String {
        frame
            .sessions
            .iter()
            .find(|s| s.key == BROWSER)
            .unwrap()
            .token
            .clone()
    }
}

// test_endpoint_token_reuse.TokenReuseTest.test_restore_after_return
#[test]
fn token_reuse_restore_after_return() {
    let mut t = setup();
    t.away(true);
    let node = t.b.back(true, None, false);
    let frame = t.e.capture().unwrap();
    assert!(!node.0.borrow().muted);
    assert_eq!(node.0.borrow().writes, [false]);
    let new_token = T::browser_token(&frame);
    assert_ne!(new_token, t.old_token);
    assert_eq!(t.b.session_value(&t.old_token), Ok(None));
    assert!(!t.e.families[0].initial.contains(&new_token));
}

// test_endpoint_token_reuse.TokenReuseTest.test_return_before_unsolo
#[test]
fn token_reuse_return_before_unsolo() {
    let mut t = setup();
    t.away(false);
    let node = t.b.back(true, None, false);
    t.e.capture().unwrap();
    assert!(node.0.borrow().muted);
    assert!(node.0.borrow().writes.is_empty());
    assert!(t.e.undo.values().any(|u| u.inherited));
    assert_eq!(t.e.restore(), Ok(true));
    assert!(!node.0.borrow().muted);
    assert_eq!(node.0.borrow().writes, [false]);
}

// test_endpoint_token_reuse.TokenReuseTest.test_snapshot_checks_old_before_overwrite
#[test]
fn token_reuse_snapshot_checks_old_before_overwrite() {
    let mut t = setup();
    t.b.away();
    let node = t.b.back(true, None, false); // 間にエンジンの取得も backend の取得も無い
    assert_eq!(t.e.restore(), Ok(true));
    assert!(!node.0.borrow().muted);
}

// test_endpoint_token_reuse.TokenReuseTest.test_same_com_object_can_reactivate
#[test]
fn token_reuse_same_com_object_can_reactivate() {
    let mut t = setup();
    t.away(true);
    let node = t.b.back(true, None, true);
    assert!(node.0.borrow().muted);
    assert_eq!(t.b.session_value(&t.old_token), Ok(None));
    assert_eq!(t.b.set_session_mute(&t.old_token, false), Ok(false));
    assert_eq!(t.b.set_session_volume(&t.old_token, 0.1), Ok(false));
    t.e.capture().unwrap();
    assert!(!node.0.borrow().muted);
}

// test_endpoint_token_reuse.TokenReuseTest.test_backend_probe_records_expiry_before_reactivation
#[test]
fn token_reuse_backend_probe_records_expiry_before_reactivation() {
    let t = setup();
    let mut b = t.b.clone();
    b.away();
    b.capture().unwrap(); // エンジンが見直す前でも、backend が Expired を記録する
    b.back(true, None, true);
    assert_eq!(b.session_value(&t.old_token), Ok(None));
}

// test_endpoint_token_reuse.TokenReuseTest.test_unmuted_first_observation_excludes_later_mute
#[test]
fn token_reuse_unmuted_first_observation_excludes_later_mute() {
    let mut t = setup();
    t.away(true);
    let node = t.b.back(false, None, false);
    t.e.capture().unwrap();
    node.0.borrow_mut().muted = true; // 使う人が後で変えたものは、Otosata の責任にしない
    t.e.capture().unwrap();
    assert!(node.0.borrow().muted);
    assert!(node.0.borrow().writes.is_empty());
}

// test_endpoint_token_reuse.TokenReuseTest.test_identifier_mismatch
#[test]
fn token_reuse_identifier_mismatch() {
    let mut t = setup();
    t.away(true);
    let node = t.b.back(true, Some("different"), false);
    t.e.capture().unwrap();
    assert!(node.0.borrow().muted);
    assert!(node.0.borrow().writes.is_empty());
}

// test_endpoint_token_reuse.TokenReuseTest.test_manual_mute_intent
#[test]
fn token_reuse_manual_mute_intent() {
    let mut t = setup();
    t.away(false);
    let node = t.b.back(true, None, false);
    let mute = req(&mut t.b, Op::Mute(true), BROWSER);
    assert_eq!(t.e.execute(&mute), Ok(true));
    assert_eq!(t.e.restore(), Ok(true));
    t.e.capture().unwrap();
    assert!(node.0.borrow().muted);
    assert_eq!(node.0.borrow().writes, [true]);
}

// test_endpoint_token_reuse.TokenReuseTest.test_new_generation_blocks_old_family
#[test]
fn token_reuse_new_generation_blocks_old_family() {
    let mut t = setup();
    t.away(true);
    let node = t.b.back(true, None, false);
    // 新しい世代がこの系統を持った。古い世代は、決してこれを戻さない。
    t.e.generation += 1;
    let token = T::browser_token(&t.b.capture().unwrap());
    let identifier = node.0.borrow().identifier.clone();
    t.e.undo.insert(
        token,
        Undo {
            original: true,
            written: true,
            key: BROWSER.to_owned(),
            endpoint: "dev-a".to_owned(),
            identifier,
            generation: t.e.generation,
            confirmed: true,
            inherited: false,
        },
    );
    t.e.capture().unwrap();
    assert!(node.0.borrow().muted);
    assert!(node.0.borrow().writes.is_empty());
    assert!(!t.e.families[0].blocked.is_empty());
}

// test_endpoint_token_reuse.TokenReuseTest.test_unconfirmed_ownership_cannot_transfer
#[test]
fn token_reuse_unconfirmed_ownership_cannot_transfer() {
    let mut t = setup();
    t.e.undo.get_mut(&t.old_token).unwrap().confirmed = false;
    t.away(true);
    let node = t.b.back(true, None, false);
    t.e.capture().unwrap();
    assert!(node.0.borrow().muted);
    assert!(node.0.borrow().writes.is_empty());
    assert!(!t.e.families[0].blocked.is_empty());
}

// test_endpoint_token_reuse.TokenReuseTest.test_unknown_state_does_not_disappear_or_replace
#[test]
fn token_reuse_unknown_state_does_not_disappear_or_replace() {
    let mut t = setup();
    t.b.old().0.borrow_mut().read_error = true;
    let node = t.b.back(true, None, false);
    let frame = t.e.capture().unwrap();
    assert!(!frame.complete);
    {
        // 並べたセッションには必ず操作できる参照がある(確かめられない再登場は並べない)
        let i = t.b.0.borrow();
        for s in &frame.sessions {
            assert!(i.book.holds(&s.token));
        }
        assert!(!i.book.knows_expired(&t.old_token));
        assert!(i.book.handle(&t.old_token).unwrap().same(&i.old));
    }
    assert!(t.e.undo.contains_key(&t.old_token));
    assert_eq!(t.e.restore(), Ok(false));
    assert!(node.0.borrow().writes.is_empty());
}

// test_endpoint_token_reuse.TokenReuseTest.test_missing_reference_is_unknown
#[test]
fn token_reuse_missing_reference_is_unknown() {
    let mut t = setup();
    t.b.0.borrow_mut().book.forget(&t.old_token);
    assert!(t.b.session_value(&t.old_token).is_err());
    let node = t.b.back(true, None, false);
    assert_eq!(t.e.restore(), Ok(false));
    assert!(t.e.undo.contains_key(&t.old_token));
    assert!(node.0.borrow().writes.is_empty());
}

// test_endpoint_token_reuse.TokenReuseTest.test_stale_normal_request_rejected
#[test]
fn token_reuse_stale_normal_request_rejected() {
    let mut t = setup();
    let stale = req(&mut t.b, Op::Mute(false), BROWSER);
    t.away(false);
    let node = t.b.back(true, None, false);
    assert_eq!(
        t.e.execute(&stale),
        Err(ExecError::Rejected(ERR_SESSIONS_CHANGED.to_owned()))
    );
    assert!(node.0.borrow().writes.is_empty());
}

// test_endpoint_token_reuse.TokenReuseTest.test_repeated_lifetime_resets_claim_and_attempt
#[test]
fn token_reuse_repeated_lifetime_resets_claim_and_attempt() {
    let mut t = setup();
    t.away(true);
    let first = t.b.back(true, None, false);
    t.e.capture().unwrap();
    assert!(!first.0.borrow().muted);
    first.0.borrow_mut().state = 2;
    let second = t.b.back(true, None, false);
    t.e.capture().unwrap();
    assert!(!second.0.borrow().muted);
    assert_eq!(second.0.borrow().writes, [false]);
}

// test_endpoint_token_reuse.TokenReuseTest.test_failed_auto_restore_not_retried
#[test]
fn token_reuse_failed_auto_restore_not_retried() {
    let mut t = setup();
    t.away(true);
    let node = t.b.back(true, None, false);
    node.0.borrow_mut().write_error = true;
    t.e.capture().unwrap();
    t.e.capture().unwrap();
    assert_eq!(node.0.borrow().writes, [false]);
    assert!(!t.e.undo.is_empty());
    node.0.borrow_mut().write_error = false;
    assert_eq!(t.e.restore(), Ok(true));
    assert!(!node.0.borrow().muted);
}

// test_endpoint_token_reuse.TokenReuseTest.test_release_unused_keeps_roots_then_releases_all
#[test]
fn token_reuse_release_unused_keeps_roots_then_releases_all() {
    let mut t = setup();
    t.away(true);
    {
        let i = t.b.0.borrow();
        assert!(i.book.holds(&t.old_token));
        assert!(i.book.knows_expired(&t.old_token));
    }
    {
        let mut i = t.b.0.borrow_mut();
        i.book.set_live(Vec::new());
        i.book.release_unused(&HashSet::new());
        assert!(i.book.is_empty());
    }
    let node = t.b.back(true, None, false);
    let frame = t.b.capture().unwrap();
    assert!(!frame.sessions.iter().any(|s| s.token == t.old_token));
    assert!(node.0.borrow().writes.is_empty());
}

#[test]
fn token_reuse_unconfirmed_root_blocks_before_release() {
    // ソロ中(解除の前)に元のセッションが消えたときも、確かめていない書き込みなら引き継がない。
    let mut t = setup();
    t.e.undo.get_mut(&t.old_token).unwrap().confirmed = false;
    t.away(false);
    let node = t.b.back(true, None, false);
    t.e.capture().unwrap();
    assert!(!t.e.undo.values().any(|u| u.inherited));
    assert!(!t.e.families[0].blocked.is_empty());
    assert!(node.0.borrow().writes.is_empty());
}

// test_endpoint_token_reuse.TokenReuseTest.test_tab_guard_delays_inherited_restore
#[test]
fn token_reuse_tab_guard_delays_inherited_restore() {
    let mut t = setup();
    t.e.tab_guard.insert(BROWSER.to_owned(), t.e.generation);
    t.away(true);
    let node = t.b.back(true, None, false);
    t.e.capture().unwrap();
    assert!(node.0.borrow().muted);
    assert!(node.0.borrow().writes.is_empty());
    let g = t.e.generation;
    let ready = req(&mut t.b, Op::TabReady(g), BROWSER);
    assert_eq!(t.e.execute(&ready), Ok(true));
    t.e.capture().unwrap();
    assert!(!node.0.borrow().muted);
}
