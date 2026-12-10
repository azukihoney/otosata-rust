//! 本物の音量に触れない、架空のアプリの Backend。Python 版 `audio.py` の `FakeBackend.demo()`。
//! 段階1a-3 では、ペインをこれで仕上げてから本物の音声につなぐ。
//! 段階2a で、全体の音量と出力先の切り替えも架空で動くようにした(`--demo` で一覧を試せる)。

use std::collections::{HashMap, HashSet};

use crate::audio::{AppInfo, AudioFrame, Device, Master, SYSTEM_KEY, SessionValue, clamp01};
use crate::audio_worker::{Backend, MasterWrite};

/// 架空の出力機器(ID・名前)。最初の1つが既定。
const DEVICES: [(&str, &str); 2] = [
    ("demo-headphones", "ヘッドホン (デモ)"),
    ("demo-speakers", "スピーカー (デモ)"),
];

/// 架空のアプリ1つ(セッション1つ)。
#[derive(Debug, Clone)]
struct DemoApp {
    key: &'static str,
    name: &'static str,
    volume: f32,
    muted: bool,
    active: bool,
}

pub struct DemoBackend {
    apps: Vec<DemoApp>,
    /// 「消えた」ことにする key。
    pub gone: HashSet<String>,
    tick: u32,
    /// いまの既定の出力機器の ID。
    endpoint: String,
    master_volume: f32,
    master_muted: bool,
}

impl DemoBackend {
    pub fn new() -> Self {
        let a = |key, name, volume, muted, active| DemoApp {
            key,
            name,
            volume,
            muted,
            active,
        };
        DemoBackend {
            apps: vec![
                a("helium", "Helium", 0.80, false, true),
                a("spotify", "Spotify", 0.55, false, true),
                a(
                    "game",
                    "とても長い名前のゲームのアプリケーション Deluxe Edition",
                    0.30,
                    false,
                    false,
                ),
                a("zoom", "Zoom Workplace", 1.0, true, false),
                a(SYSTEM_KEY, "システム音", 0.6, false, false),
            ],
            gone: HashSet::new(),
            tick: 0,
            endpoint: DEVICES[0].0.to_owned(),
            master_volume: 0.6,
            master_muted: false,
        }
    }

    /// 書き込む先の名前。本物と同じく出力先を含むので、切り替えると別の token になる。
    fn token(&self, key: &str) -> String {
        format!("{}\0demo:{key}", self.endpoint)
    }

    fn find(&mut self, token: &str) -> Option<&mut DemoApp> {
        let endpoint = self.endpoint.clone();
        let gone = &self.gone;
        self.apps
            .iter_mut()
            .find(|a| format!("{endpoint}\0demo:{}", a.key) == token && !gone.contains(a.key))
    }

    fn device_name(&self) -> &'static str {
        DEVICES
            .iter()
            .find(|(id, _)| *id == self.endpoint)
            .map_or("出力", |(_, name)| name)
    }
}

impl Default for DemoBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend for DemoBackend {
    fn capture(&mut self) -> Result<AudioFrame, String> {
        let live: Vec<&DemoApp> = self
            .apps
            .iter()
            .filter(|a| !self.gone.contains(a.key))
            .collect();
        Ok(AudioFrame {
            endpoint: self.endpoint.clone(),
            apps: live
                .iter()
                .map(|a| AppInfo {
                    key: a.key.to_owned(),
                    name: a.name.to_owned(),
                    exe: String::new(),
                    volume: a.volume,
                    muted: a.muted,
                    active: a.active,
                    session_count: 1,
                    is_system: a.key == SYSTEM_KEY,
                    ids: Default::default(),
                })
                .collect(),
            master: Some(Master {
                device_id: self.endpoint.clone(),
                device_name: self.device_name().to_owned(),
                volume: self.master_volume,
                muted: self.master_muted,
            }),
            sessions: live
                .iter()
                .map(|a| SessionValue {
                    token: self.token(a.key),
                    key: a.key.to_owned(),
                    muted: a.muted,
                    identifier: String::new(),
                })
                .collect(),
            complete: true,
        })
    }

    fn session_value(&mut self, token: &str) -> Result<Option<SessionValue>, String> {
        Ok(self.find(token).map(|a| SessionValue {
            token: token.to_owned(),
            key: a.key.to_owned(),
            muted: a.muted,
            identifier: String::new(),
        }))
    }

    fn set_session_volume(&mut self, token: &str, volume: f32) -> Result<bool, String> {
        Ok(self
            .find(token)
            .map(|a| a.volume = clamp01(volume))
            .is_some())
    }

    fn set_session_mute(&mut self, token: &str, muted: bool) -> Result<bool, String> {
        Ok(self.find(token).map(|a| a.muted = muted).is_some())
    }

    fn read_devices(&mut self) -> Result<Vec<Device>, String> {
        Ok(DEVICES
            .iter()
            .map(|(id, name)| Device {
                id: (*id).to_owned(),
                name: (*name).to_owned(),
                is_default: *id == self.endpoint,
            })
            .collect())
    }

    fn set_master(&mut self, endpoint: &str, write: MasterWrite) -> Result<bool, String> {
        if endpoint != self.endpoint {
            return Ok(false);
        }
        match write {
            MasterWrite::Volume(v) => self.master_volume = clamp01(v),
            MasterWrite::Mute(m) => self.master_muted = m,
        }
        Ok(true)
    }

    fn set_default_device(&mut self, id: &str) -> Result<bool, String> {
        if !DEVICES.iter().any(|(d, _)| *d == id) {
            return Ok(false);
        }
        self.endpoint = id.to_owned();
        Ok(true)
    }

    /// 鳴っている行を揺らす(ミュート中・止まっている行は 0)。
    fn peaks(&mut self) -> Result<(HashMap<String, f32>, f32), String> {
        self.tick = self.tick.wrapping_add(1);
        let t = self.tick as f32;
        let peaks: HashMap<String, f32> = self
            .apps
            .iter()
            .enumerate()
            .filter(|(_, a)| !self.gone.contains(a.key))
            .map(|(i, a)| {
                let level = if a.active && !a.muted {
                    a.volume * (0.55 + 0.4 * (t * 0.7 + i as f32).sin().abs())
                } else {
                    0.0
                };
                (a.key.to_owned(), level)
            })
            .collect();
        let master = if self.master_muted {
            0.0
        } else {
            peaks.values().copied().fold(0.0, f32::max) * self.master_volume
        };
        Ok((peaks, master))
    }

    fn release_unused(&mut self, _owned: &HashSet<String>) {}

    fn close(&mut self) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(key: &str) -> String {
        DemoBackend::new().token(key)
    }

    // test_audio.FakeBackendTest.test_set_and_gone
    #[test]
    fn fake_backend_set_and_gone() {
        let mut fb = DemoBackend::new();
        assert_eq!(fb.set_session_volume(&token("spotify"), 1.7), Ok(true));
        let frame = fb.capture().unwrap();
        let spotify = frame.apps.iter().find(|a| a.key == "spotify").unwrap();
        assert_eq!(spotify.volume, 1.0);
        fb.gone.insert("spotify".to_owned());
        assert_eq!(fb.set_session_volume(&token("spotify"), 0.2), Ok(false));
        assert_eq!(fb.set_session_mute(&token("spotify"), true), Ok(false));
        assert_eq!(fb.session_value(&token("spotify")), Ok(None));
        let frame = fb.capture().unwrap();
        assert!(frame.apps.iter().all(|a| a.key != "spotify"));
        assert!(frame.sessions.iter().all(|s| s.key != "spotify"));
    }

    // test_audio.FakeBackendTest.test_snapshot_is_a_copy
    #[test]
    fn fake_backend_snapshot_is_a_copy() {
        // Rust では capture() が持ち主ごと値を返すので、写しを書き換えても元は変わらない。
        let mut fb = DemoBackend::new();
        let mut frame = fb.capture().unwrap();
        frame.apps[0].volume = 0.0;
        assert_ne!(fb.capture().unwrap().apps[0].volume, 0.0);
    }

    #[test]
    fn demo_switches_device_and_master() {
        // --demo で出力先の一覧を試せる: 切り替えると全体の行の名前と、書き込む先(token)が変わる。
        let mut fb = DemoBackend::new();
        let before = fb.capture().unwrap();
        assert_eq!(fb.set_default_device("demo-speakers"), Ok(true));
        assert_eq!(fb.set_default_device("nothing"), Ok(false));
        let after = fb.capture().unwrap();
        assert_eq!(
            after.master.as_ref().unwrap().device_name,
            "スピーカー (デモ)"
        );
        assert_ne!(before.sessions[0].token, after.sessions[0].token);
        let defaults: Vec<_> = fb
            .read_devices()
            .unwrap()
            .into_iter()
            .filter(|d| d.is_default)
            .map(|d| d.id)
            .collect();
        assert_eq!(defaults, ["demo-speakers"]);
        // 前の出力先へ頼んだ全体の音量は書かない
        assert_eq!(
            fb.set_master("demo-headphones", MasterWrite::Volume(0.1)),
            Ok(false)
        );
        assert_eq!(
            fb.set_master("demo-speakers", MasterWrite::Mute(true)),
            Ok(true)
        );
        assert!(fb.capture().unwrap().master.unwrap().muted);
    }

    #[test]
    fn demo_runs_through_the_worker() {
        use crate::audio_worker::{AudioService, COMMAND_TIMEOUT, Factory, Op};
        use std::time::{Duration, Instant};
        let factory: Factory = Box::new(|| Ok(Box::new(DemoBackend::new()) as Box<dyn Backend>));
        let mut s = AudioService::new(factory, COMMAND_TIMEOUT, || {});
        s.start().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !s.is_ready() && Instant::now() < deadline {
            s.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(s.apps().len(), 5);
        let id = s.request(Op::Mute(true), "helium");
        let mut done = false;
        while !done && Instant::now() < deadline {
            done = s.pump().iter().any(|e| {
                matches!(e, crate::audio_worker::AudioEvent::Command { id: i, status: crate::audio_worker::CommandStatus::Done, .. } if *i == id)
            });
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(done);
        assert!(s.apps().iter().find(|a| a.key == "helium").unwrap().muted);
        s.shutdown();
        while !s.worker_finished() && Instant::now() < deadline {
            s.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(s.worker_finished());
    }
}
