//! 帳簿のテスト(段階2c)。Python 版 `test_solo_reborn.RebornCoreTest` の帳簿の分と、偽のセッション。
//! 偽のセッション `Node` は、`audio_worker` の token の使い回しのテスト(`tests/token_reuse.rs`)でも使う。

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

/// 偽のセッション1つ(Python 版 `test_endpoint_token_reuse.Session`)。同じ物を共有して、テストから状態を変える。
#[derive(Debug)]
pub(crate) struct NodeState {
    pub pid: u32,
    /// Core Audio の状態(0: 止まっている、1: 鳴っている、2: Expired)。
    pub state: u8,
    pub muted: bool,
    pub identifier: String,
    /// 状態を読むと失敗する。
    pub read_error: bool,
    /// 書くと失敗する(書く前に覚えはする)。
    pub write_error: bool,
    /// 書こうとしたミュートの値。
    pub writes: Vec<bool>,
}

#[derive(Debug, Clone)]
pub(crate) struct Node(pub Rc<RefCell<NodeState>>);

impl Node {
    pub fn new(pid: u32, muted: bool, identifier: Option<&str>) -> Self {
        Node(Rc::new(RefCell::new(NodeState {
            pid,
            state: 1,
            muted,
            identifier: identifier.map_or(format!("sid-{pid}"), str::to_owned),
            read_error: false,
            write_error: false,
            writes: Vec::new(),
        })))
    }

    pub fn same(&self, other: &Node) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl SessionHandle for Node {
    fn is_expired(&self) -> Result<bool, String> {
        let s = self.0.borrow();
        if s.read_error {
            return Err("state unknown".to_owned());
        }
        Ok(s.state == 2)
    }

    fn muted(&self) -> Result<bool, String> {
        Ok(self.0.borrow().muted)
    }

    fn set_muted(&self, muted: bool) -> Result<(), String> {
        let mut s = self.0.borrow_mut();
        s.writes.push(muted);
        if s.write_error {
            return Err("write failed".to_owned());
        }
        s.muted = muted;
        Ok(())
    }

    fn set_volume(&self, _volume: f32) -> Result<(), String> {
        Ok(())
    }
}

fn entry(node: &Node) -> Entry<Node> {
    Entry {
        key: "browser".to_owned(),
        identifier: node.0.borrow().identifier.clone(),
        handle: node.clone(),
    }
}

// test_solo_reborn.RebornCoreTest.test_missing_handle_is_unknown_but_expired_is_gone
#[test]
fn reborn_core_missing_handle_is_unknown_but_expired_is_gone() {
    let mut book: SessionBook<Node> = SessionBook::new();
    assert_eq!(book.session_value("lost"), Err(ERR_MISSING.to_owned()));
    let node = Node::new(20, false, None);
    node.0.borrow_mut().state = 2;
    let token = book
        .remember("dev-a\0inst".to_owned(), entry(&node))
        .unwrap();
    assert_eq!(book.session_value(&token), Ok(None));
}

// test_solo_reborn.RebornCoreTest.test_inactive_session_keeps_identifier
#[test]
fn reborn_core_inactive_session_keeps_identifier() {
    let mut book: SessionBook<Node> = SessionBook::new();
    let node = Node::new(20, true, Some("browser-session"));
    node.0.borrow_mut().state = 0;
    let token = book
        .remember("dev-a\0inst".to_owned(), entry(&node))
        .unwrap();
    let value = book.session_value(&token).unwrap().unwrap();
    assert_eq!(value.identifier, "browser-session");
    assert!(value.muted);
}

#[test]
fn book_reuses_token_while_alive_and_renews_after_expiry() {
    let mut book: SessionBook<Node> = SessionBook::new();
    let first = Node::new(20, false, None);
    let t1 = book.remember("i".to_owned(), entry(&first)).unwrap();
    let t2 = book.remember("i".to_owned(), entry(&first)).unwrap();
    assert_eq!(t1, t2); // 生きている間は同じ token
    first.0.borrow_mut().state = 2;
    let second = Node::new(20, true, None);
    let t3 = book.remember("i".to_owned(), entry(&second)).unwrap();
    assert_ne!(t1, t3); // Expired の後の同じ識別子は、新しい番号
    // 古い token には書かない(新しいセッションへ届かない)
    assert_eq!(book.set_mute(&t1, false), Ok(false));
    assert!(second.0.borrow().writes.is_empty());
}
