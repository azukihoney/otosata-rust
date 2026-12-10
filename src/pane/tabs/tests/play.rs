//! Python 版 `tests/test_1d_pane.py`(`PlaybackTest` → `playback_`、`HelpersTest` → `helpers_`)。
//! `HelpersTest.test_fmt_time` は `pane/playback.rs` の中。
//!
//! 時間はテストが進める(Python 版の `row.base_mono = time.monotonic() - 5` の代わりに、時計を 5 秒進める)。

use std::time::Duration;

use super::*;
use crate::bridge::MediaLength;
use crate::pane::playback::{SEEK_CHANGED_NOTE, SEEK_SEND, fmt_time};
use crate::pane_view::{GLYPH_PAUSE, GLYPH_PLAY};

/// Python 版の `tab(...)`(1d の既定: 再生中・30 秒・長さ 600 秒・シークできる・世代 "g")。
#[derive(Clone)]
struct P {
    paused: bool,
    t: f64,
    duration: MediaLength,
    seekable: bool,
    discarded: bool,
    frozen: bool,
    kept: bool,
    gen_id: &'static str,
    target: bool,
    advancing: Option<bool>,
}

impl Default for P {
    fn default() -> Self {
        P {
            paused: false,
            t: 30.0,
            duration: MediaLength::Seconds(600.0),
            seekable: true,
            discarded: false,
            frozen: false,
            kept: false,
            gen_id: "g",
            target: true,
            advancing: None,
        }
    }
}

impl P {
    fn tab(&self) -> TabInfo {
        let mut info = t1(10);
        info.audible = !self.paused;
        info.discarded = self.discarded;
        info.frozen = self.frozen;
        info.kept = self.kept;
        info.target = self.target.then(|| Target {
            frame_id: 0,
            gen_id: self.gen_id.to_owned(),
            eid: 1,
            volume: 0.5,
            muted: false,
            paused: self.paused,
            current_time: self.t,
            duration: self.duration,
            seekable: self.seekable,
            advancing: self.advancing,
        });
        info
    }
}

/// Python 版の setUp: 再生中のタブを1つ渡して開き、そのタブの行を選ぶ。
fn setup() -> T {
    let mut t = T::bare(DemoPort::demo(), true);
    t.set_tabs(vec![P::default().tab()]);
    t.open();
    t.select("tab:10");
    t
}

fn set(t: &mut T, p: P) {
    t.set_tabs(vec![p.tab()]);
}

fn shift_key(t: &mut T, k: Key) {
    t.pane.key(k, true, &mut t.port, t.now);
    t.drain();
}

fn play_row(t: &T) -> &crate::pane::playback::PlayRow {
    t.row("tab:10").play.as_ref().unwrap()
}

fn note_text(t: &T) -> Option<String> {
    t.row("tab:10").note.as_ref().map(|n| n.text.clone())
}

fn seeks(t: &T) -> Vec<Call> {
    t.calls
        .iter()
        .filter(|c| matches!(c, Call::Seek(..)))
        .cloned()
        .collect()
}

/// 描くものの一覧に、その文があるか。
fn drawn_text(t: &T, text: &str) -> bool {
    let l = layout(&t.pane, 320, 1000, 96);
    draw_list(&t.pane, &l, &LIGHT)
        .iter()
        .any(|d| matches!(d, Draw::Text { text: s, .. } if s == text))
}

// ---- 再生・一時停止

#[test]
fn playback_space_pauses_playing_tab() {
    let mut t = setup();
    t.key(Key::Space);
    assert_eq!(t.calls.last(), Some(&Call::Pause(10, "g".into())));
}

#[test]
fn playback_space_plays_paused_tab() {
    let mut t = setup();
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    );
    t.key(Key::Space);
    assert_eq!(t.calls.last(), Some(&Call::Play(10, "g".into())));
}

#[test]
fn playback_space_uses_paused_even_when_clock_is_deferred() {
    let mut t = setup();
    for (paused, glyph) in [(false, GLYPH_PAUSE), (true, GLYPH_PLAY)] {
        set(
            &mut t,
            P {
                paused,
                advancing: Some(false),
                ..P::default()
            },
        );
        assert_eq!(play_row(&t).playing(), !paused);
        assert!(drawn_text(&t, &glyph.to_string()));
        t.key(Key::Space);
        let want = if paused {
            Call::Play(10, "g".into())
        } else {
            Call::Pause(10, "g".into())
        };
        assert_eq!(t.calls.last(), Some(&want));
    }
}

#[test]
fn playback_play_is_not_shown_until_extension_reports() {
    // 拒否を成功に見せない(SPEC §7 1d): 送っただけでは ⏸ にしない
    let mut t = setup();
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    );
    let i = t.index("tab:10");
    t.pane.toggle_play(i, t.now); // ▶ を押した
    t.drain();
    assert!(matches!(t.calls.last(), Some(Call::Play(..))));
    assert!(!play_row(&t).playing());
    set(&mut t, P::default()); // 本当に鳴り始めたという知らせ
    assert!(play_row(&t).playing());
}

#[test]
fn playback_refused_play_shows_reason() {
    let mut t = setup();
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    );
    t.key(Key::Space);
    t.reply_last(false, "NotAllowedError");
    let note = note_text(&t).unwrap();
    assert!(note.contains("拒否") && note.contains("タブ"), "{note}");
    assert!(!play_row(&t).playing()); // 再生中に見せない
}

#[test]
fn playback_success_clears_note() {
    let mut t = setup();
    t.key(Key::Space);
    t.reply_last(false, "no response");
    assert!(note_text(&t).unwrap().contains("応答がありません"));
    t.key(Key::Space);
    t.reply_last(true, "");
    assert_eq!(note_text(&t), None);
}

#[test]
fn playback_unknown_result_ignored() {
    let mut t = setup();
    t.pane.tab_result(9999, false, "timeout", t.now);
    assert_eq!(note_text(&t), None);
}

#[test]
fn playback_still_frozen_message() {
    let mut t = setup();
    set(
        &mut t,
        P {
            frozen: true,
            ..P::default()
        },
    );
    t.key(Key::Space);
    assert_eq!(t.calls.last(), Some(&Call::Pause(10, "g".into())));
    t.reply_last(false, "still frozen");
    let note = note_text(&t).unwrap();
    assert!(note.contains("起こせませんでした"));
    assert!(note.contains("タブへ移動(Enter)して起こしてください"));
}

#[test]
fn playback_stale_message() {
    let mut t = setup();
    t.key(Key::Space);
    t.reply_last(false, "stale");
    assert!(note_text(&t).unwrap().contains("ページが変わりました"));
}

#[test]
fn playback_command_uses_latest_generation() {
    // ページが移ったら、次の命令は新しい世代あてに送る(古い世代へ送らない)
    let mut t = setup();
    set(
        &mut t,
        P {
            gen_id: "new",
            ..P::default()
        },
    );
    t.key(Key::Space);
    assert_eq!(t.calls.last(), Some(&Call::Pause(10, "new".into())));
}

// ---- シーク

#[test]
fn playback_shift_arrows_seek_relative() {
    let mut t = setup();
    shift_key(&mut t, Key::Right);
    assert_eq!(t.calls.last(), Some(&Call::Seek(10, 10.0, true)));
    t.wait(SEEK_SEND.as_millis() as u64 + 80);
    shift_key(&mut t, Key::Left);
    assert_eq!(t.calls.last(), Some(&Call::Seek(10, -10.0, true)));
    assert!(t.volumes().is_empty()); // 音量は変えない
}

#[test]
fn playback_held_shift_arrow_is_batched() {
    // 押しっぱなしで1回ずつ送ると、YouTube の読み込みが詰まって再生が遅れた(11/19 ユーザー報告)
    let mut t = setup();
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    );
    for _ in 0..6 {
        shift_key(&mut t, Key::Right);
    }
    assert_eq!(seeks(&t), [Call::Seek(10, 10.0, true)]); // 最初の1回だけすぐ
    assert_eq!(play_row(&t).position(t.now) as i64, 90); // 表示は押した分だけ進む
    t.wait(SEEK_SEND.as_millis() as u64 + 80);
    assert_eq!(seeks(&t)[1..], [Call::Seek(10, 50.0, true)]); // 残りはまとめて1回
    t.wait(SEEK_SEND.as_millis() as u64 + 80);
    assert_eq!(seeks(&t).len(), 2); // 溜まっていなければ送らない
}

#[test]
fn playback_plain_arrows_still_volume() {
    let mut t = setup();
    t.key(Key::Right);
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert!(matches!(t.calls.last(), Some(Call::Volume(..))));
}

#[test]
fn playback_seek_hold_then_real_position() {
    let mut t = setup();
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    );
    shift_key(&mut t, Key::Right);
    assert_eq!(play_row(&t).position(t.now) as i64, 40);
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    ); // 遅れて届いた古い位置
    assert_eq!(play_row(&t).position(t.now) as i64, 40);
    t.wait(LOCAL_HOLD.as_millis() as u64 + 10); // Python 版の seek_hold_until = 0.0 の代わり
    set(
        &mut t,
        P {
            paused: true,
            t: 41.5,
            ..P::default()
        },
    ); // 実際の位置で直す
    assert_eq!(play_row(&t).position(t.now) as i64, 41);
    assert!(drawn_text(&t, "0:41"));
}

#[test]
fn playback_failed_seek_drops_hold() {
    let mut t = setup();
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    );
    shift_key(&mut t, Key::Right);
    t.reply_last(false, "not seekable");
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    );
    assert_eq!(play_row(&t).position(t.now) as i64, 30);
    assert!(note_text(&t).unwrap().contains("シークできません"));
}

#[test]
fn playback_click_on_seek_bar_commits_once() {
    let mut t = setup();
    set(
        &mut t,
        P {
            paused: true,
            t: 0.0,
            duration: MediaLength::Seconds(100.0),
            ..P::default()
        },
    );
    let i = t.index("tab:10");
    t.pane.seek_drag_start(i, 750, t.now); // 4分の3の位置を押して
    t.pane.seek_drag_end(t.now); // 離す
    t.drain();
    let s = seeks(&t);
    assert_eq!(s.len(), 1);
    let Call::Seek(_, value, relative) = s[0] else {
        unreachable!()
    };
    assert!(!relative); // 絶対位置
    assert!((55.0..=90.0).contains(&value), "{value}");
}

#[test]
fn playback_dragging_seek_keeps_pane_open() {
    let mut t = setup();
    let i = t.index("tab:10");
    t.pane.seek_drag_start(i, 500, t.now);
    assert!(t.pane.is_dragging());
    t.pane.mouse_enter();
    t.pane.mouse_leave(t.now);
    t.wait(1000);
    assert!(t.pane.is_open()); // 掴んでいる間は閉じない
    t.pane.seek_drag_end(t.now);
    assert!(!t.pane.is_dragging());
}

#[test]
fn playback_wheel_on_seek_bar_changes_volume() {
    let mut t = setup();
    let i = t.index("tab:10");
    // シークバーの上のホイールも、行の音量へ(行の上のどこで回しても同じ)
    let l = layout(&t.pane, 320, 1000, 96);
    let seek = l
        .rows
        .iter()
        .find(|r| r.index == i)
        .and_then(|r| r.play)
        .and_then(|p| p.seek)
        .unwrap();
    let (x, y) = ((seek.left + seek.right) / 2, (seek.top + seek.bottom) / 2);
    assert_eq!(crate::pane_view::row_at(&l, x, y), Some(i));
    let before = t.row("tab:10").volume;
    t.pane.wheel_row(i, 120, &mut t.port, t.now);
    assert_eq!(t.row("tab:10").volume, before + crate::pane::WHEEL_STEP);
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert!(seeks(&t).is_empty());
}

#[test]
fn playback_position_advances_while_playing() {
    let mut t = setup();
    set(&mut t, P::default());
    let later = t.now + Duration::from_secs(5); // 最後の知らせから5秒経った
    assert_eq!(fmt_time(play_row(&t).position(later)), "0:35");
    let much_later = t.now + Duration::from_secs(10_000);
    assert_eq!(play_row(&t).position(much_later), 600.0); // 長さを超えない
}

#[test]
fn playback_position_frozen_while_paused() {
    let mut t = setup();
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    );
    let later = t.now + Duration::from_secs(5);
    assert_eq!(fmt_time(play_row(&t).position(later)), "0:30");
}

#[test]
fn playback_live_shows_label_and_no_seek() {
    let mut t = setup();
    set(
        &mut t,
        P {
            duration: MediaLength::Live,
            seekable: false,
            ..P::default()
        },
    );
    assert!(drawn_text(&t, "LIVE"));
    let l = layout(&t.pane, 320, 1000, 96);
    let i = t.index("tab:10");
    let play = l.rows.iter().find(|r| r.index == i).unwrap().play.unwrap();
    assert_eq!(play.seek, None); // シークバーを出さない
    shift_key(&mut t, Key::Right);
    assert!(seeks(&t).is_empty());
}

#[test]
fn playback_unknown_duration_disables_seek() {
    let mut t = setup();
    set(
        &mut t,
        P {
            duration: MediaLength::Unknown,
            seekable: false,
            ..P::default()
        },
    );
    assert!(!play_row(&t).can_seek(false));
    assert!(drawn_text(&t, "--:--"));
}

#[test]
fn playback_not_seekable() {
    let mut t = setup();
    set(
        &mut t,
        P {
            seekable: false,
            ..P::default()
        },
    );
    assert!(!play_row(&t).can_seek(false));
    shift_key(&mut t, Key::Left);
    assert!(seeks(&t).is_empty());
}

#[test]
fn playback_no_target_hides_seek_line() {
    let mut t = setup();
    set(
        &mut t,
        P {
            target: false,
            ..P::default()
        },
    );
    assert!(t.row("tab:10").play.is_none());
    t.key(Key::Space);
    assert!(t.calls.is_empty());
}

// ---- 休止・凍結・保護

#[test]
fn playback_discarded_tab_wakes_on_play() {
    let mut t = setup();
    set(
        &mut t,
        P {
            discarded: true,
            paused: true,
            ..P::default()
        },
    );
    assert_eq!(t.row("tab:10").badge(), Some("休止中"));
    assert!(!t.row("tab:10").volume_usable());
    assert!(!play_row(&t).can_seek(false));
    t.key(Key::Space);
    assert_eq!(t.calls.last(), Some(&Call::Activate(10))); // 中身が無いので起こす
    assert!(!t.pane.is_closing()); // 拡張の返事までは閉じない
    t.reply_last(true, "");
    assert!(t.pane.is_closing());
}

#[test]
fn playback_discarded_tab_does_not_send_volume_or_seek() {
    let mut t = setup();
    set(
        &mut t,
        P {
            discarded: true,
            paused: true,
            ..P::default()
        },
    );
    t.key(Key::Right);
    shift_key(&mut t, Key::Right);
    t.wait(TAB_SEND.as_millis() as u64 + 60);
    assert!(t.calls.is_empty());
}

#[test]
fn playback_frozen_and_kept_badges() {
    let mut t = setup();
    set(
        &mut t,
        P {
            frozen: true,
            ..P::default()
        },
    );
    assert_eq!(t.row("tab:10").badge(), Some("凍結中"));
    set(
        &mut t,
        P {
            kept: true,
            ..P::default()
        },
    );
    assert_eq!(t.row("tab:10").badge(), Some("保護"));
    set(&mut t, P::default());
    assert_eq!(t.row("tab:10").badge(), None);
}

#[test]
fn playback_gone_row_ignores_play() {
    let mut t = setup();
    t.set_tabs(vec![]);
    assert!(t.row("tab:10").gone);
    t.key(Key::Space);
    assert!(t.calls.is_empty());
}

// ---- HelpersTest

#[test]
fn helpers_failure_message_fallback() {
    let m = failure_message("seek", "weird");
    assert!(m.contains("シーク") && m.contains("weird"), "{m}");
}

// ---- 1d で新しく書いた決まり

#[test]
fn seek_drag_is_cancelled_when_the_video_changes() {
    // 掴んでいる間に動画が変わったら、前の動画の位置を次の動画へ送らない(Python 版の _on_seek_committed)。
    let mut t = setup();
    let i = t.index("tab:10");
    t.pane.seek_drag_start(i, 500, t.now);
    set(
        &mut t,
        P {
            gen_id: "next",
            ..P::default()
        },
    );
    t.pane.seek_drag_end(t.now);
    t.drain();
    assert!(seeks(&t).is_empty());
    assert_eq!(note_text(&t).as_deref(), Some(SEEK_CHANGED_NOTE));
}

#[test]
fn playing_row_redraws_when_the_second_changes() {
    // 再生中は、表示の秒が変わったときだけ描き直す(50ms ごとに全部を描き直さない)。
    let mut t = setup();
    t.now += Duration::from_millis(400);
    t.pane.tick(t.now, true, &mut t.port);
    t.now += Duration::from_millis(100); // まだ同じ秒(30.4 → 30.5 秒)
    let same_second = t.pane.tick(t.now, true, &mut t.port);
    assert!(!same_second.contains(&Effect::Redraw));
    t.now += Duration::from_millis(1000);
    let next = t.pane.tick(t.now, true, &mut t.port);
    assert!(next.contains(&Effect::Redraw));
    // 止まっていれば、秒が変わらないので描き直さない
    set(
        &mut t,
        P {
            paused: true,
            ..P::default()
        },
    );
    t.pane.tick(t.now, true, &mut t.port);
    t.now += Duration::from_millis(2000);
    let paused = t.pane.tick(t.now, true, &mut t.port);
    assert!(!paused.contains(&Effect::Redraw));
}

#[test]
fn deferred_clock_does_not_advance() {
    // 拡張が「進んでいない見込み」(advancing=false)と言ったら、再生中でも表示の時刻を足さない(SPEC §5)。
    let mut t = setup();
    set(
        &mut t,
        P {
            advancing: Some(false),
            ..P::default()
        },
    );
    let later = t.now + Duration::from_secs(5);
    assert_eq!(fmt_time(play_row(&t).position(later)), "0:30");
    assert!(play_row(&t).playing()); // 記号は再生中のまま
}

#[test]
fn discarded_tab_shows_play_mark() {
    // 休止中のタブは、拡張が再生中と言っていても ▶(押すと起こす)。
    let mut t = setup();
    set(
        &mut t,
        P {
            discarded: true,
            ..P::default()
        },
    );
    assert!(!play_row(&t).playing());
    assert!(drawn_text(&t, &GLYPH_PLAY.to_string()));
}

#[test]
fn same_sample_again_does_not_reset_the_clock() {
    // 同じ標本が届き直しただけなら、時計を合わせ直さない(表示が 30 秒へ戻ってガタつかない)。
    let mut t = setup();
    set(&mut t, P::default());
    t.now += Duration::from_secs(3);
    set(&mut t, P::default()); // 同じ位置・同じ状態がもう一度
    assert_eq!(fmt_time(play_row(&t).position(t.now)), "0:33");
}

#[test]
fn absolute_seek_drops_pending_relative_seeks() {
    // Shift+→ で溜めている分があっても、シークバーで決めた位置が勝つ(あとから相対の分を送らない)。
    let mut t = setup();
    shift_key(&mut t, Key::Right); // すぐ送る
    shift_key(&mut t, Key::Right); // 溜める
    let i = t.index("tab:10");
    t.pane.seek_drag_start(i, 500, t.now);
    t.pane.seek_drag_end(t.now);
    t.drain();
    t.wait(SEEK_SEND.as_millis() as u64 + 80);
    assert_eq!(
        seeks(&t),
        [Call::Seek(10, 10.0, true), Call::Seek(10, 300.0, false)]
    );
}
