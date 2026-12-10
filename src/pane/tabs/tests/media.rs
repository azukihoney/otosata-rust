//! Python 版 `tests/test_1e.py` の `MediaTest` → `media_`(段階1e-3。アプリの行の SMTC の再生バー)。
//! Python 版の PaneBase と同じく、開いた後に SMTC の読み取り(mpv の「曲」)が届く。

use std::time::Duration;

use crate::audio::AppInfo;
use crate::pane::playback::{SEEK_CHANGED_NOTE, SEEK_SEND, fmt_time};
use crate::smtc::MediaInfo;

use super::*;

fn mk(key: &str, name: &str, active: bool, ids: &[&str], system: bool) -> AppInfo {
    AppInfo {
        key: key.to_owned(),
        name: name.to_owned(),
        exe: String::new(),
        volume: 0.5,
        muted: false,
        active,
        session_count: 1,
        is_system: system,
        ids: ids.iter().map(|s| s.to_string()).collect(),
    }
}

fn apps() -> Vec<AppInfo> {
    vec![
        mk("helium", "Helium", true, &[], false),
        mk("mpv", "mpv", true, &["mpv.exe"], false),
        mk("zoom", "Zoom", false, &[], false),
        mk("game", "Game", false, &[], false),
        mk("system", "システム音", false, &[], true),
    ]
}

/// Python 版の `media(...)`(既定: mpv.exe・曲・再生中・30 秒・長さ 600 秒・シークできる)。
#[derive(Clone)]
struct M {
    aumid: &'static str,
    title: &'static str,
    playing: bool,
    position: f64,
    duration: f64,
}

impl Default for M {
    fn default() -> Self {
        M {
            aumid: "mpv.exe",
            title: "曲",
            playing: true,
            position: 30.0,
            duration: 600.0,
        }
    }
}

impl M {
    fn info(&self) -> MediaInfo {
        MediaInfo {
            aumid: self.aumid.to_owned(),
            title: self.title.to_owned(),
            artist: String::new(),
            playing: self.playing,
            position: self.position,
            duration: crate::bridge::MediaLength::Seconds(self.duration),
            seekable: true,
            can_play: true,
            can_pause: true,
            track: (self.title.to_owned(), String::new()),
        }
    }
}

fn setup_with(enabled: bool) -> T {
    let mut t = T::bare(DemoPort::with_apps(apps()), true);
    t.pane.set_media_enabled(enabled);
    t.open();
    t.pane.set_media(vec![M::default().info()], t.now); // 開いた後に SMTC の読み取りが届く
    t
}

fn setup() -> T {
    setup_with(true)
}

fn set_media(t: &mut T, list: &[M]) {
    let media = list.iter().map(M::info).collect();
    t.pane.set_media(media, t.now);
}

fn bar(t: &T, key: &str) -> bool {
    t.row(key).play.is_some()
}

fn shift(t: &mut T, k: Key) {
    t.pane.key(k, true, &mut t.port, t.now);
    t.drain();
}

fn medias(t: &T) -> Vec<Call> {
    t.calls
        .iter()
        .filter(|c| matches!(c, Call::Media(..)))
        .cloned()
        .collect()
}

fn note(t: &T, key: &str) -> String {
    t.row(key)
        .note
        .as_ref()
        .map(|n| n.text.clone())
        .unwrap_or_default()
}

#[test]
fn media_bound_row_shows_bar_others_not() {
    let t = setup();
    assert!(bar(&t, "mpv"));
    let l = layout(&t.pane, 320, 1000, 96);
    let drawn = draw_list(&t.pane, &l, &LIGHT);
    assert!(
        drawn
            .iter()
            .any(|d| matches!(d, Draw::Text { text, .. } if text == "10:00"))
    );
    for k in ["helium", "zoom", "system"] {
        assert!(!bar(&t, k), "{k}");
    }
}

#[test]
fn media_browser_never_bound() {
    let mut t = setup();
    let i = t.index("helium");
    t.pane.rows[i].ids = ["helium.6qdj".to_owned()].into_iter().collect();
    set_media(
        &mut t,
        &[M {
            aumid: "Helium.6QDJ",
            ..M::default()
        }],
    );
    assert!(!bar(&t, "helium"));
}

#[test]
fn media_ambiguous_shows_nothing() {
    let mut t = setup();
    set_media(
        &mut t,
        &[
            M {
                title: "A",
                ..M::default()
            },
            M {
                title: "B",
                ..M::default()
            },
        ],
    );
    assert!(!bar(&t, "mpv"));
    t.select("mpv");
    t.key(Key::Space);
    shift(&mut t, Key::Right);
    assert!(medias(&t).is_empty());
}

#[test]
fn media_space_toggles_without_choosing_direction() {
    // 向きは送る直前の本当の状態で決める(ペインの表示は古いことがある: 11/19 ユーザー報告)
    let mut t = setup();
    t.select("mpv");
    t.key(Key::Space);
    assert_eq!(
        t.calls.last(),
        Some(&Call::Media("toggle", "mpv.exe".into(), 0.0, "曲".into()))
    );
}

#[test]
fn media_stale_media_dropped_on_reopen() {
    let mut t = setup();
    t.key(Key::Escape);
    t.wait(250);
    t.open();
    assert!(!bar(&t, "mpv")); // 閉じている間の古い状態は出さない
    t.select("mpv");
    t.key(Key::Space);
    assert!(medias(&t).is_empty()); // 読み直しが届くまでは送らない
    set_media(&mut t, &[M::default()]);
    assert!(bar(&t, "mpv"));
}

#[test]
fn media_play_not_shown_until_report() {
    let mut t = setup();
    set_media(
        &mut t,
        &[M {
            playing: false,
            ..M::default()
        }],
    );
    t.select("mpv");
    t.key(Key::Space);
    assert!(!t.row("mpv").play.as_ref().unwrap().playing()); // ▶ のまま
}

#[test]
fn media_shift_arrows_send_absolute() {
    let mut t = setup();
    set_media(
        &mut t,
        &[M {
            playing: false,
            position: 30.0,
            ..M::default()
        }],
    );
    t.select("mpv");
    shift(&mut t, Key::Right);
    assert_eq!(
        t.calls.last(),
        Some(&Call::Media("seek", "mpv.exe".into(), 40.0, "曲".into()))
    ); // 最初の1回はすぐ(SMTC は絶対の位置で)
    for _ in 0..4 {
        shift(&mut t, Key::Left);
    }
    assert_eq!(medias(&t).len(), 1); // 続けて来た分は溜める
    t.wait(SEEK_SEND.as_millis() as u64 + 80);
    assert_eq!(medias(&t).len(), 2); // まとめて1回
    assert!(matches!(t.calls.last(), Some(Call::Media("seek", _, v, _)) if *v == 0.0)); // 0 より前にしない
}

#[test]
fn media_seek_cancelled_when_track_changes_while_held() {
    let mut t = setup();
    set_media(
        &mut t,
        &[M {
            playing: false,
            position: 0.0,
            duration: 100.0,
            ..M::default()
        }],
    );
    let i = t.index("mpv");
    t.pane.seek_drag_start(i, 750, t.now);
    set_media(
        &mut t,
        &[M {
            title: "次の曲",
            playing: false,
            position: 0.0,
            duration: 100.0,
            ..M::default()
        }],
    );
    t.pane.seek_drag_end(t.now);
    t.drain();
    assert!(medias(&t).is_empty());
    assert!(note(&t, "mpv").contains("取り消しました"));
    assert_eq!(note(&t, "mpv"), SEEK_CHANGED_NOTE);
}

#[test]
fn media_seek_click_sends_once() {
    let mut t = setup();
    set_media(
        &mut t,
        &[M {
            playing: false,
            position: 0.0,
            duration: 100.0,
            ..M::default()
        }],
    );
    let i = t.index("mpv");
    t.pane.seek_drag_start(i, 750, t.now);
    t.pane.seek_drag_end(t.now);
    t.drain();
    let m = medias(&t);
    assert_eq!(m.len(), 1);
    assert!(matches!(&m[0], Call::Media("seek", _, v, _) if *v == 75.0));
}

#[test]
fn media_failure_message_is_app_specific() {
    let mut t = setup();
    t.select("mpv");
    t.key(Key::Space);
    t.reply_last(false, "ambiguous");
    let n = note(&t, "mpv");
    assert!(n.contains("複数"), "{n}");
    assert!(!n.contains("タブ"), "{n}");
}

#[test]
fn media_unbinding_hides_bar() {
    let mut t = setup();
    set_media(&mut t, &[]);
    assert!(!bar(&t, "mpv"));
}

#[test]
fn media_position_interpolates() {
    let mut t = setup();
    set_media(
        &mut t,
        &[M {
            playing: true,
            position: 30.0,
            ..M::default()
        }],
    );
    let later = t.now + Duration::from_secs(3);
    let p = t.row("mpv").play.as_ref().unwrap().position(later);
    assert_eq!(fmt_time(p), "0:33");
}

#[test]
fn media_no_media_ctl_means_no_binding() {
    let t = setup_with(false);
    assert!(!bar(&t, "mpv"));
}

// ---- 1e-3 で足した確かめ

#[test]
fn system_sound_is_never_bound() {
    // システム音の行は、名前が当てはまっても結び付けない。
    let mut t = setup();
    let i = t.index("system");
    t.pane.rows[i].ids = ["sys.app".to_owned()].into_iter().collect();
    set_media(
        &mut t,
        &[M {
            aumid: "sys.app",
            ..M::default()
        }],
    );
    assert!(!bar(&t, "system"));
}

#[test]
fn shift_seek_does_not_go_past_the_end() {
    // SMTC へは絶対の位置で送るので、長さを超えないように止める。
    let mut t = setup();
    set_media(
        &mut t,
        &[M {
            playing: false,
            position: 595.0,
            ..M::default()
        }],
    );
    t.select("mpv");
    shift(&mut t, Key::Right);
    assert_eq!(
        t.calls.last(),
        Some(&Call::Media("seek", "mpv.exe".into(), 600.0, "曲".into()))
    );
}

#[test]
fn app_that_appears_later_gets_its_bar() {
    // 開いている間に現れたアプリにも、届いている SMTC の読み取りを結び付ける。
    let mut t = setup();
    set_media(
        &mut t,
        &[
            M::default(),
            M {
                aumid: "vlc.exe",
                title: "映画",
                ..M::default()
            },
        ],
    );
    let mut apps = t.port.apps.clone();
    apps.push(mk("vlc", "VLC", true, &["vlc.exe"], false));
    t.port.apps = apps.clone();
    t.pane.apply_apps(&apps);
    assert!(bar(&t, "vlc"));
}
