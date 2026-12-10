//! Python 版 `tests/test_1e.py` の SMTC の分(`MatchTest` → `match_`、`ReadSessionTest` → `read_session_`、
//! `CommandTest` → `command_`)と、`tests/test_1e_r35.py` の `ReadSessionR35Test` → `read_session_r35_`、
//! `WatcherR35Test` → `watcher_r35_`。
//!
//! `MatchTest.test_session_ids`(行の名前の集まりの作り方)は、1a-2 で `audio.rs` の
//! `ids_are_exe_name_and_aumid_lowercase` として移し済み。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// 2026-11-19 12:00 UTC ごろ(WinRT の DateTime の形)。
const NOW: i64 = UNIX_EPOCH + 1_795_089_600 * TICKS_PER_S;

fn secs(s: f64) -> i64 {
    (s * TICKS_PER_S as f64).round() as i64
}

fn media(aumid: &str, title: &str) -> MediaInfo {
    MediaInfo {
        aumid: aumid.to_owned(),
        title: title.to_owned(),
        artist: String::new(),
        playing: true,
        position: 30.0,
        duration: MediaLength::Seconds(600.0),
        seekable: true,
        can_play: true,
        can_pause: true,
        track: (title.to_owned(), String::new()),
    }
}

fn ids(list: &[(&str, &[&str])]) -> Vec<(String, BTreeSet<String>)> {
    list.iter()
        .map(|(k, names)| (k.to_string(), names.iter().map(|n| n.to_string()).collect()))
        .collect()
}

// ---- MatchTest

#[test]
fn match_unique_match() {
    let ids = ids(&[("mpv", &["mpv.exe"]), ("spot", &["spotify.exe"])]);
    let out = match_media(&ids, &[media("mpv.exe", "曲"), media("Other.App", "曲")]);
    assert_eq!(out.keys().collect::<Vec<_>>(), ["mpv"]);
}

#[test]
fn match_case_insensitive() {
    let ids = ids(&[("mpv", &["mpv.exe"])]);
    assert!(match_media(&ids, &[media("MPV.EXE", "曲")]).contains_key("mpv"));
}

#[test]
fn match_two_sessions_same_name_is_ambiguous() {
    // 11/19 実測: mpv を2つ開くと同じ「mpv.exe」が2つ出る → どちらとも結ばない
    let ids = ids(&[("mpv", &["mpv.exe"])]);
    let out = match_media(&ids, &[media("mpv.exe", "A"), media("mpv.exe", "B")]);
    assert!(out.is_empty());
}

#[test]
fn match_two_rows_same_name_is_ambiguous() {
    let ids = ids(&[("a", &["x.exe"]), ("b", &["x.exe"])]);
    assert!(match_media(&ids, &[media("x.exe", "曲")]).is_empty());
}

#[test]
fn match_one_row_two_different_names_is_ambiguous() {
    let ids = ids(&[("a", &["x.exe", "pkg!app"])]);
    assert!(match_media(&ids, &[media("x.exe", "曲"), media("pkg!App", "曲")]).is_empty());
}

// ---- ReadSessionTest(Python 版の fake_session の既定: 再生中・100 秒・長さ 600・NOW に更新)

fn timeline() -> Timeline {
    Timeline {
        status: STATUS_PLAYING,
        rate: Some(1.0),
        start: 0,
        end: secs(600.0),
        position: secs(100.0),
        updated: NOW,
        can_seek: true,
        can_play: true,
        can_pause: true,
    }
}

fn read(t: Timeline) -> MediaInfo {
    read_session("mpv.exe", &t, "曲", "", NOW)
}

#[test]
fn read_session_playing_adds_elapsed_since_update() {
    let m = read(Timeline {
        updated: NOW - secs(5.0),
        ..timeline()
    });
    assert!(m.playing);
    assert!((m.position - 105.0).abs() < 1e-9);
    assert_eq!(m.duration, MediaLength::Seconds(600.0));
}

#[test]
fn read_session_paused_does_not_advance() {
    let m = read(Timeline {
        status: 5,
        updated: NOW - secs(5.0),
        ..timeline()
    });
    assert!(!m.playing);
    assert!((m.position - 100.0).abs() < 1e-9);
}

#[test]
fn read_session_rate_and_clamp() {
    let m = read(Timeline {
        position: secs(590.0),
        rate: Some(2.0),
        updated: NOW - secs(10.0),
        ..timeline()
    });
    assert_eq!(m.position, 600.0); // 長さを超えない
}

#[test]
fn read_session_start_offset() {
    let m = read(Timeline {
        start: secs(10.0),
        position: secs(40.0),
        end: secs(110.0),
        status: 5,
        ..timeline()
    });
    assert_eq!(
        (m.position, m.duration),
        (30.0, MediaLength::Seconds(100.0))
    );
}

#[test]
fn read_session_unknown_duration_and_bad_timestamp() {
    // 1601 年(WinRT の DateTime の 0)の更新時刻は足さない
    let m = read(Timeline {
        end: 0,
        position: secs(5.0),
        updated: 0,
        ..timeline()
    });
    assert_eq!(m.duration, MediaLength::Unknown);
    assert!((m.position - 5.0).abs() < 1e-9);
}

// ---- ReadSessionR35Test

#[test]
fn read_session_r35_integer_ticks_and_timedelta() {
    // Rust 版の WinRT は時間を 100ns 単位の整数で返す(Python の timedelta の形は無い)。
    assert_eq!(seconds(20_000_000), 2.0);
    assert_eq!(seconds(0), 0.0);
}

#[test]
fn read_session_r35_rate_without_end_clamp() {
    for (rate, playing, expected) in [(2.0, true, 110.0), (1.0, true, 105.0), (2.0, false, 100.0)] {
        let m = read(Timeline {
            end: secs(1000.0),
            rate: Some(rate),
            status: if playing { STATUS_PLAYING } else { 5 },
            updated: NOW - secs(5.0),
            ..timeline()
        });
        assert_eq!(m.duration, MediaLength::Seconds(1000.0));
        assert_eq!(m.position, expected, "{rate} {playing}");
    }
}

#[test]
fn read_session_r35_naive_update_is_utc() {
    // Python 版は「時刻の帯が付いていない更新時刻は UTC」を確かめていた。WinRT の DateTime は
    // いつも UTC なので、その形は来ない。UTC の 5 秒前として確かめる。速さが読めなければ 1倍。
    let m = read(Timeline {
        end: secs(1000.0),
        rate: None,
        updated: NOW - secs(5.0),
        ..timeline()
    });
    assert_eq!(m.position, 105.0);
}

#[test]
fn read_session_r35_future_update_does_not_rewind() {
    for (offset, expected) in [(5.0, 100.0), (-5.0, 105.0)] {
        let m = read(Timeline {
            end: secs(1000.0),
            updated: NOW + secs(offset),
            ..timeline()
        });
        assert_eq!(m.position, expected, "{offset}");
    }
}

#[test]
fn read_session_r35_position_floor_preserves_positive() {
    for (position, expected) in [(5.0, 0.0), (40.0, 30.0)] {
        let m = read(Timeline {
            start: secs(10.0),
            end: secs(1000.0),
            position: secs(position),
            status: 5,
            ..timeline()
        });
        assert_eq!(m.position, expected, "{position}");
    }
}

// ---- 偽の窓口(命令のテスト用。スレッドをまたがないので Rc で共有する)

/// 偽のセッション(Python 版の fake_session)。命令は覚えておく。
struct FakeData {
    aumid: String,
    timeline: Cell<Timeline>,
    title: String,
    props_fail: Cell<bool>,
    ok: bool,
    calls: RefCell<Vec<String>>,
}

struct FakeSession(Rc<FakeData>);

impl SmtcSession for FakeSession {
    fn aumid(&self) -> String {
        self.0.aumid.clone()
    }
    fn timeline(&self) -> Result<Timeline, String> {
        Ok(self.0.timeline.get())
    }
    fn props(&self) -> Result<(String, String), String> {
        if self.0.props_fail.get() {
            return Err("timeout".to_owned());
        }
        Ok((self.0.title.clone(), String::new()))
    }
    fn play(&self, play: bool) -> Result<bool, String> {
        self.0
            .calls
            .borrow_mut()
            .push(if play { "play" } else { "pause" }.to_owned());
        Ok(self.0.ok)
    }
    fn seek(&self, ticks: i64) -> Result<bool, String> {
        self.0.calls.borrow_mut().push(format!("seek {ticks}"));
        Ok(self.0.ok)
    }
}

fn fake(aumid: &str, title: &str, t: Timeline, ok: bool) -> Rc<FakeData> {
    Rc::new(FakeData {
        aumid: aumid.to_owned(),
        timeline: Cell::new(t),
        title: title.to_owned(),
        props_fail: Cell::new(false),
        ok,
        calls: RefCell::new(Vec::new()),
    })
}

struct FakeManager(Vec<Rc<FakeData>>);

impl SmtcManager for FakeManager {
    fn sessions(&self) -> Result<Vec<Box<dyn SmtcSession>>, String> {
        Ok(self
            .0
            .iter()
            .map(|d| Box::new(FakeSession(Rc::clone(d))) as Box<dyn SmtcSession>)
            .collect())
    }
}

/// 窓口をはじめから持たせた本体(Python 版の `w._sessions = ...` の代わり)。
fn engine(sessions: Vec<Rc<FakeData>>) -> SmtcEngine {
    let mut e = SmtcEngine::new(Box::new(|| Err("unused".to_owned())));
    e.manager = Some(Box::new(FakeManager(sessions)));
    e
}

fn track(title: &str) -> (String, String) {
    (title.to_owned(), String::new())
}

// ---- CommandTest(命令の直前の確かめ。スレッドを使わずに直接呼ぶ)

#[test]
fn command_play_ok() {
    let s = fake(
        "mpv.exe",
        "曲",
        Timeline {
            status: 5,
            ..timeline()
        },
        true,
    );
    let mut e = engine(vec![Rc::clone(&s)]);
    let r = e.execute("MPV.exe", &SmtcOp::Play(true), &track("曲"), NOW);
    assert_eq!(r, (true, String::new()));
    assert_eq!(*s.calls.borrow(), ["play"]);
}

#[test]
fn command_toggle_direction_from_fresh_state() {
    // ペインが「再生中」と思っていても、本当に止まっていれば再生を送る(11/19 ユーザー報告の再現)
    let paused = Timeline {
        status: 5,
        can_play: true,
        can_pause: false,
        ..timeline()
    };
    let s = fake("mpv.exe", "曲", paused, true);
    let mut e = engine(vec![Rc::clone(&s)]);
    assert_eq!(
        e.execute("mpv.exe", &SmtcOp::Toggle, &track("曲"), NOW),
        (true, String::new())
    );
    assert_eq!(*s.calls.borrow(), ["play"]);
    let playing = Timeline {
        status: STATUS_PLAYING,
        can_play: false,
        can_pause: true,
        ..timeline()
    };
    let s = fake("mpv.exe", "曲", playing, true);
    let mut e = engine(vec![Rc::clone(&s)]);
    assert_eq!(
        e.execute("mpv.exe", &SmtcOp::Toggle, &track("曲"), NOW),
        (true, String::new())
    );
    assert_eq!(*s.calls.borrow(), ["pause"]);
}

#[test]
fn command_title_read_failure_reuses_last_title() {
    // 曲名の取得が期限に間に合わなくても「変わった」と見誤らない
    let s = fake("mpv.exe", "曲", timeline(), true);
    let mut e = engine(vec![Rc::clone(&s)]);
    let first = e.props_of(&FakeSession(Rc::clone(&s)));
    s.props_fail.set(true);
    let second = e.props_of(&FakeSession(Rc::clone(&s)));
    assert_eq!((first, second), (track("曲"), track("曲")));
    // 命令の直前の確かめも、直前の曲名で通る
    assert_eq!(
        e.execute("mpv.exe", &SmtcOp::Seek(10.0), &track("曲"), NOW),
        (true, String::new())
    );
}

#[test]
fn command_ambiguous_sends_nothing() {
    let a = fake("mpv.exe", "A", timeline(), true);
    let b = fake("mpv.exe", "B", timeline(), true);
    let mut e = engine(vec![Rc::clone(&a), Rc::clone(&b)]);
    let r = e.execute("mpv.exe", &SmtcOp::Play(false), &track("A"), NOW);
    assert_eq!(r, (false, "ambiguous".to_owned()));
    assert!(a.calls.borrow().is_empty() && b.calls.borrow().is_empty());
}

#[test]
fn command_changed_track_sends_nothing() {
    let s = fake("mpv.exe", "次の曲", timeline(), true);
    let mut e = engine(vec![Rc::clone(&s)]);
    let r = e.execute("mpv.exe", &SmtcOp::Seek(10.0), &track("曲"), NOW);
    assert_eq!(r, (false, "changed".to_owned()));
    assert!(s.calls.borrow().is_empty());
}

#[test]
fn command_gone() {
    let mut e = engine(vec![]);
    assert_eq!(
        e.execute("mpv.exe", &SmtcOp::Play(true), &track("曲"), NOW),
        (false, "gone".to_owned())
    );
}

#[test]
fn command_refused_by_capability_and_by_app() {
    let no_pause = Timeline {
        can_pause: false,
        ..timeline()
    };
    let s = fake("mpv.exe", "曲", no_pause, true);
    let mut e = engine(vec![Rc::clone(&s)]);
    assert_eq!(
        e.execute("mpv.exe", &SmtcOp::Play(false), &track("曲"), NOW),
        (false, "refused".to_owned())
    );
    assert!(s.calls.borrow().is_empty());
    // 再生の印が無いアプリへは、再生も送らない
    let no_play = Timeline {
        status: 5,
        can_play: false,
        ..timeline()
    };
    let s = fake("mpv.exe", "曲", no_play, true);
    let mut e = engine(vec![Rc::clone(&s)]);
    assert_eq!(
        e.execute("mpv.exe", &SmtcOp::Play(true), &track("曲"), NOW),
        (false, "refused".to_owned())
    );
    assert!(s.calls.borrow().is_empty());
    // アプリが断った
    let s = fake(
        "mpv.exe",
        "曲",
        Timeline {
            status: 5,
            ..timeline()
        },
        false,
    );
    let mut e = engine(vec![s]);
    assert_eq!(
        e.execute("mpv.exe", &SmtcOp::Play(true), &track("曲"), NOW),
        (false, "refused".to_owned())
    );
}

#[test]
fn command_seek_ticks_with_start_and_clamp() {
    let t = Timeline {
        start: secs(10.0),
        end: secs(110.0),
        position: secs(20.0),
        ..timeline()
    };
    let s = fake("mpv.exe", "曲", t, true);
    let mut e = engine(vec![Rc::clone(&s)]);
    let (ok, _) = e.execute("mpv.exe", &SmtcOp::Seek(30.0), &track("曲"), NOW);
    assert!(ok);
    assert_eq!(*s.calls.borrow(), [format!("seek {}", 40 * TICKS_PER_S)]);
    let s = fake("mpv.exe", "曲", t, true);
    let mut e = engine(vec![Rc::clone(&s)]);
    e.execute("mpv.exe", &SmtcOp::Seek(999.0), &track("曲"), NOW);
    assert_eq!(*s.calls.borrow(), [format!("seek {}", 110 * TICKS_PER_S)]);
}

#[test]
fn command_not_seekable() {
    let no_seek = Timeline {
        can_seek: false,
        ..timeline()
    };
    let s = fake("mpv.exe", "曲", no_seek, true);
    let mut e = engine(vec![Rc::clone(&s)]);
    assert_eq!(
        e.execute("mpv.exe", &SmtcOp::Seek(1.0), &track("曲"), NOW),
        (false, "not seekable".to_owned())
    );
    assert!(s.calls.borrow().is_empty());
}

// ---- WatcherR35Test
// Python 版は asyncio の繰り返しを手で1回ずつ進めて確かめていた。Rust 版は、1回ぶん(`poll_once`)を直接呼ぶ。
// 命令の結果のあとすぐ読む決まりだけは、本物のスレッドで確かめる。

/// スレッドをまたげる偽の窓口(Send が要る): 決まった一覧を返す。読んだ回数を数え、決めた回で失敗する。
struct SendManager {
    reads: Arc<AtomicUsize>,
    fail_reads: Arc<Mutex<Vec<bool>>>,
}

struct SendSession;

impl SmtcSession for SendSession {
    fn aumid(&self) -> String {
        "fixture.exe".to_owned()
    }
    fn timeline(&self) -> Result<Timeline, String> {
        Ok(Timeline {
            status: 5,
            ..timeline()
        })
    }
    fn props(&self) -> Result<(String, String), String> {
        Ok(("track".to_owned(), "artist".to_owned()))
    }
    fn play(&self, _play: bool) -> Result<bool, String> {
        Ok(true)
    }
    fn seek(&self, _ticks: i64) -> Result<bool, String> {
        Ok(true)
    }
}

fn next_flag(list: &Mutex<Vec<bool>>) -> bool {
    let mut f = list.lock().unwrap();
    if f.is_empty() { false } else { f.remove(0) }
}

impl SmtcManager for SendManager {
    fn sessions(&self) -> Result<Vec<Box<dyn SmtcSession>>, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if next_flag(&self.fail_reads) {
            return Err("fixture-read-failure".to_owned());
        }
        Ok(vec![Box::new(SendSession)])
    }
}

struct Counters {
    created: Arc<AtomicUsize>,
    reads: Arc<AtomicUsize>,
    /// 窓口を作る回ごとに、失敗させるか。
    fail_create: Arc<Mutex<Vec<bool>>>,
    /// 一覧を読む回ごとに、失敗させるか。
    fail_reads: Arc<Mutex<Vec<bool>>>,
}

fn counters() -> Counters {
    Counters {
        created: Arc::new(AtomicUsize::new(0)),
        reads: Arc::new(AtomicUsize::new(0)),
        fail_create: Arc::new(Mutex::new(Vec::new())),
        fail_reads: Arc::new(Mutex::new(Vec::new())),
    }
}

fn factory(c: &Counters) -> ManagerFactory {
    let (created, reads) = (Arc::clone(&c.created), Arc::clone(&c.reads));
    let (fail_create, fail_reads) = (Arc::clone(&c.fail_create), Arc::clone(&c.fail_reads));
    Box::new(move || {
        created.fetch_add(1, Ordering::SeqCst);
        if next_flag(&fail_create) {
            return Err("timeout".to_owned()); // 期限までに窓口が届かなかった
        }
        Ok(Box::new(SendManager {
            reads: Arc::clone(&reads),
            fail_reads: Arc::clone(&fail_reads),
        }) as Box<dyn SmtcManager>)
    })
}

#[test]
fn watcher_r35_poll_only_while_active() {
    let c = counters();
    let mut e = SmtcEngine::new(factory(&c));
    assert_eq!(e.poll_once(false, NOW), None);
    assert_eq!(c.reads.load(Ordering::SeqCst), 0); // 閉じている間は読まない
    assert_eq!(e.poll_once(true, NOW).map(|m| m.len()), Some(1));
    assert_eq!(c.reads.load(Ordering::SeqCst), 1);
    assert_eq!(e.poll_once(false, NOW), None);
    assert_eq!(c.reads.load(Ordering::SeqCst), 1);
}

#[test]
fn watcher_r35_manager_deadline_and_success() {
    // 窓口が期限までに届かなかったら、その回は空。次の回で頼み直す。届いた窓口は使い回す。
    let c = counters();
    c.fail_create.lock().unwrap().push(true);
    let mut e = SmtcEngine::new(factory(&c));
    assert_eq!(e.poll_once(true, NOW), Some(Vec::new()));
    assert!(e.manager.is_none());
    assert_eq!(e.poll_once(true, NOW).map(|m| m.len()), Some(1));
    assert_eq!(e.poll_once(true, NOW).map(|m| m.len()), Some(1));
    assert_eq!(c.created.load(Ordering::SeqCst), 2); // 失敗1回+成功1回(成功した窓口は使い回す)
}

#[test]
fn watcher_r35_failed_manager_is_reacquired() {
    // 一覧が読めなくなった窓口は捨てて、空の一覧を知らせる。次の回で作り直す。
    let c = counters();
    c.fail_reads.lock().unwrap().push(true);
    let mut e = SmtcEngine::new(factory(&c));
    assert_eq!(e.poll_once(true, NOW), Some(Vec::new()));
    assert!(e.manager.is_none(), "failed manager must be discarded");
    assert_eq!(c.created.load(Ordering::SeqCst), 1);
    assert_eq!(e.poll_once(true, NOW).map(|m| m.len()), Some(1));
    assert_eq!(c.created.load(Ordering::SeqCst), 2);
    assert_eq!(e.poll_once(true, NOW).map(|m| m.len()), Some(1));
    assert_eq!(c.created.load(Ordering::SeqCst), 2);
}

#[test]
fn watcher_r35_read_failure_clears_then_recovers() {
    let c = counters();
    *c.fail_reads.lock().unwrap() = vec![false, true, false];
    let mut e = SmtcEngine::new(factory(&c));
    let lens: Vec<usize> = (0..3)
        .map(|_| e.poll_once(true, NOW).unwrap().len())
        .collect();
    assert_eq!(lens, [1, 0, 1]);
}

#[test]
fn watcher_r35_command_result_then_wake() {
    // 命令の結果を知らせたら、次の読み直し(60 秒後)を待たずにすぐ読む(本物のスレッドで)。
    let c = counters();
    let f = factory(&c);
    let mut s = SmtcService::start(move || f, Duration::from_secs(60), || {}).unwrap();
    s.set_active(true);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut events = Vec::new();
    while !events.iter().any(|e| matches!(e, SmtcEvent::Media(_))) && Instant::now() < deadline {
        events.extend(s.pump());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!events.is_empty(), "開いた瞬間に読む");
    let reads_before = c.reads.load(Ordering::SeqCst);
    let id = s.command(
        "fixture.exe",
        SmtcOp::Seek(10.0),
        &("track".into(), "artist".into()),
    );
    assert!(id >= FIRST_ID);
    let mut after = Vec::new();
    while after.len() < 2 && Instant::now() < deadline {
        after.extend(s.pump());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        after.first(),
        Some(&SmtcEvent::Result {
            id,
            ok: true,
            error: String::new()
        })
    );
    assert!(matches!(after.get(1), Some(SmtcEvent::Media(m)) if m.len() == 1));
    // 命令の確かめで1回、結果のあとの読み直しで1回
    assert_eq!(c.reads.load(Ordering::SeqCst), reads_before + 2);
    s.stop();
}
