//! テストの部品(タブの行のテストが使う、デモのアプリの音声の窓口)。
//!
//! 命令はその場で効かせる(Python 版の同期の FakeBackend と同じ)。結果は届けない(タブのテストでは使わない)。

use std::collections::HashMap;

use super::{AudioPort, percent};
use crate::audio::AppInfo;
use crate::audio_demo::DemoBackend;
use crate::audio_worker::{Backend, Op};

pub struct DemoPort {
    pub apps: Vec<AppInfo>,
    /// 行ごとのピーク(Python 版の FakeBackend.levels)。
    pub levels: HashMap<String, f32>,
    /// 頼まれた命令の行(何も頼んでいないことを確かめる)。
    pub requests: Vec<String>,
    last_id: u64,
}

impl DemoPort {
    pub fn demo() -> Self {
        DemoPort {
            apps: DemoBackend::new().capture().unwrap().apps,
            levels: HashMap::new(),
            requests: Vec::new(),
            last_id: 0,
        }
    }

    /// 決めたアプリだけで作る(Python 版の `FakeBackend([...])`)。
    pub fn with_apps(apps: Vec<AppInfo>) -> Self {
        DemoPort {
            apps,
            levels: HashMap::new(),
            requests: Vec::new(),
            last_id: 0,
        }
    }

    pub fn vol(&self, key: &str) -> i32 {
        percent(self.apps.iter().find(|a| a.key == key).unwrap().volume)
    }
}

impl AudioPort for DemoPort {
    fn apps(&self) -> &[AppInfo] {
        &self.apps
    }

    fn request(&mut self, op: Op, key: &str) -> u64 {
        self.last_id += 1;
        self.requests.push(key.to_owned());
        if let Some(app) = self.apps.iter_mut().find(|a| a.key == key) {
            match op {
                Op::Volume(v) => app.volume = crate::audio::clamp01(v),
                Op::Mute(m) => app.muted = m,
                _ => {}
            }
        }
        self.last_id
    }

    fn poll_state(&mut self) {}

    fn ready(&self) -> bool {
        true
    }

    fn error(&self) -> &str {
        ""
    }

    fn has_output(&self) -> bool {
        true
    }

    fn peak(&self, key: &str) -> f32 {
        self.levels.get(key).copied().unwrap_or(0.0)
    }
}
