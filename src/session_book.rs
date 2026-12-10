//! 音声セッションの「書き込む先の名前(token)」と、その寿命の帳簿(段階2c)。Windows に触らない。
//!
//! Python 版 `audio.py` の `CoreAudioBackend` の `_session_handles`・`_session_tokens`・`_expired_sessions`・
//! `_remember_session`・`_session_expired`・`session_value`・`release_unused` にあたる。段階1a-2 では
//! `core_audio.rs` の中に COM の型と一緒に書いていたが、判断を COM なしで確かめられるように、ここへ出した。
//!
//! 決まり(11/21 PC-A: 戻ってきた機器で、同じ InstanceIdentifier のセッションが作り直された件。SPEC §9):
//! - token は「出力先 ID \0 InstanceIdentifier \0 通し番号」。同じ InstanceIdentifier でも、前のセッションが
//!   Expired になっていれば **新しい番号** にする(古い token の所有記録が、新しいセッションへ書かないように)。
//! - 一度 Expired と確かめた token は、同じ COM の物が生き返っても Expired のまま(書かない・読めば None)。
//! - 参照が無い・状態を読めない、は「消えた」ではなく「分からない」(`Err`)。消えたことにしない。

use std::collections::{HashMap, HashSet};

use crate::audio::{SessionValue, clamp01};

/// 1つのセッションの参照(本番は COM、テストは偽物)。どれもワーカーのスレッドだけで使う。
pub trait SessionHandle {
    /// Expired(終わった)か。読めなければ `Err`。
    fn is_expired(&self) -> Result<bool, String>;
    fn muted(&self) -> Result<bool, String>;
    fn set_muted(&self, muted: bool) -> Result<(), String>;
    fn set_volume(&self, volume: f32) -> Result<(), String>;
}

/// 帳簿の1行。
pub struct Entry<H> {
    /// どの行(アプリ)のセッションか。
    pub key: String,
    /// 再起動をまたぐ系統(SessionIdentifier)。分からなければ空。
    pub identifier: String,
    pub handle: H,
}

pub const ERR_MISSING: &str = "session reference missing; disappearance not confirmed";

pub struct SessionBook<H> {
    /// token → 参照。
    sessions: HashMap<String, Entry<H>>,
    /// 「出力先 ID \0 InstanceIdentifier」→ いまの token。
    tokens: HashMap<String, String>,
    serial: u64,
    /// Expired と確かめた token。
    expired: HashSet<String>,
    /// 直近の列挙に出てきたセッション。
    live: Vec<SessionValue>,
}

impl<H> Default for SessionBook<H> {
    fn default() -> Self {
        SessionBook {
            sessions: HashMap::new(),
            tokens: HashMap::new(),
            serial: 0,
            expired: HashSet::new(),
            live: Vec::new(),
        }
    }
}

impl<H: SessionHandle> SessionBook<H> {
    pub fn new() -> Self {
        Self::default()
    }

    /// token のセッションが Expired か。参照が無ければ「消えたかどうか分からない」ので `Err`。
    pub fn is_expired(&mut self, token: &str) -> Result<bool, String> {
        if self.expired.contains(token) {
            return Ok(true);
        }
        let entry = self.sessions.get(token).ok_or(ERR_MISSING)?;
        if entry.handle.is_expired()? {
            self.expired.insert(token.to_owned());
            return Ok(true);
        }
        Ok(false)
    }

    /// 列挙の前に、覚えている参照の Expired を記録しておく(列挙が、同じ InstanceIdentifier の参照を
    /// 上書きする前に)。読めないものは飛ばす(消えたとはしない)。
    pub fn probe_known(&mut self) {
        let known: Vec<String> = self.sessions.keys().cloned().collect();
        for token in known {
            let _ = self.is_expired(&token);
        }
    }

    /// 列挙で見つけたセッションの token を決め、参照を覚える。前の同じ識別子が Expired なら新しい番号にする。
    /// 前のものの状態を読めなければ `Err`(別の参照で覆わない。呼び出し元は「列挙が欠けた」として飛ばす)。
    pub fn remember(&mut self, instance: String, entry: Entry<H>) -> Result<String, String> {
        let reuse = match self.tokens.get(&instance).cloned() {
            Some(token) => (!self.is_expired(&token)?).then_some(token),
            None => None,
        };
        let token = match reuse {
            Some(token) => token,
            None => {
                self.serial += 1;
                let token = format!("{instance}\0{}", self.serial);
                self.tokens.insert(instance, token.clone());
                token
            }
        };
        self.sessions.insert(token.clone(), entry);
        Ok(token)
    }

    /// 直近の列挙に出てきたセッション(`release_unused` が残すもの)。
    pub fn set_live(&mut self, live: Vec<SessionValue>) {
        self.live = live;
    }

    pub fn live(&self) -> &[SessionValue] {
        &self.live
    }

    /// token のセッションの今の値。Expired なら `Ok(None)`、参照が無い・読めないなら `Err`。
    pub fn session_value(&mut self, token: &str) -> Result<Option<SessionValue>, String> {
        if !self.sessions.contains_key(token) {
            return Err(ERR_MISSING.to_owned());
        }
        if self.is_expired(token)? {
            return Ok(None);
        }
        let entry = &self.sessions[token];
        Ok(Some(SessionValue {
            token: token.to_owned(),
            key: entry.key.clone(),
            muted: entry.handle.muted()?,
            identifier: entry.identifier.clone(),
        }))
    }

    /// 書ける参照。無い・Expired なら None(書けないと分かっている)。
    fn writable(&mut self, token: &str) -> Result<Option<&H>, String> {
        if !self.sessions.contains_key(token) || self.is_expired(token)? {
            return Ok(None);
        }
        Ok(self.sessions.get(token).map(|e| &e.handle))
    }

    pub fn set_mute(&mut self, token: &str, muted: bool) -> Result<bool, String> {
        let Some(h) = self.writable(token)? else {
            return Ok(false);
        };
        h.set_muted(muted)?;
        Ok(true)
    }

    pub fn set_volume(&mut self, token: &str, volume: f32) -> Result<bool, String> {
        let Some(h) = self.writable(token)? else {
            return Ok(false);
        };
        h.set_volume(clamp01(volume))?;
        Ok(true)
    }

    /// 直近の列挙に無く、`owned`(ソロの所有記録・引継ぎの元)にも無いセッションの参照を捨てる。
    pub fn release_unused(&mut self, owned: &HashSet<String>) {
        let keep: HashSet<&String> = self.live.iter().map(|s| &s.token).chain(owned).collect();
        self.sessions.retain(|token, _| keep.contains(token));
        self.tokens.retain(|_, token| keep.contains(token));
        self.expired.retain(|token| keep.contains(token));
    }

    /// 全部捨てる(COM を終える前に)。
    pub fn clear(&mut self) {
        self.sessions.clear();
        self.tokens.clear();
        self.expired.clear();
        self.live.clear();
    }

    /// その token の参照を持っているか(テスト・確かめ用)。
    pub fn holds(&self, token: &str) -> bool {
        self.sessions.contains_key(token)
    }

    /// その token を Expired と記録しているか(テスト・確かめ用)。
    pub fn knows_expired(&self, token: &str) -> bool {
        self.expired.contains(token)
    }

    /// 帳簿が空か(テスト・確かめ用)。
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty() && self.tokens.is_empty() && self.expired.is_empty()
    }

    /// その token の参照(テストで、同じ物かを確かめる)。
    pub fn handle(&self, token: &str) -> Option<&H> {
        self.sessions.get(token).map(|e| &e.handle)
    }

    /// 参照を1つ捨てる(テストで「参照が無い」形を作る)。
    pub fn forget(&mut self, token: &str) {
        self.sessions.remove(token);
    }
}

#[cfg(test)]
pub(crate) mod tests;
