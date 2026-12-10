//! ペインの状態機械(段階1a-3)。Python 版 `pane.py` の `Pane` のうち、1a に入る分。
//!
//! Windows には触らない。入力(キー・クリック・カーソルの出入り・フォーカス・時間)を受けて状態を変え、
//! 窓に対してやること(`Effect`)を返す。窓の側(`src/win/pane_window.rs`)は、借用を外してから
//! それを Win32 で行う(学習ノート03の再入の問題を避けるため)。
//!
//! 段階1a-4 で、本物の音声の結果を待つ扱いを足した: ミュートは結果が届くまで成功の表示にしない、
//! 200ms 待っても結果が来なければ行に「変更を確認中です」、失敗はその場で行に知らせる、
//! 上の段に「取得中」「出力機器がありません」「エラー」を出す(Python 版の `_request_audio`・`_audio_result`・
//! `_update_audio_note`)。
//!
//! 段階1b で、行のピークメーターと、行の上のホイールでの音量を足した(Python 版の `Meter`・`AppRow.wheelEvent`)。
//!
//! 段階1c-2 で、ブラウザのタブの行を足した(入れ子・音量・ミュート・タブへ移動・消えたタブ・接続の表示)。
//! タブまわりは `pane/tabs.rs`。
//!
//! 段階1d で、タブの行に再生バー(再生/一時停止・再生位置・シーク)を足した。`pane/playback.rs`。
//!
//! 段階1e-1 で、開いたときの並びを Python 版と同じにした: 鳴っている → 「音声プロセス(無音/停止) (N)」の
//! 見出しの下に畳んだ組 → システム音。あわせて、アプリの行の Enter でそのアプリの窓を前に出す。
//!
//! 段階2a で、一番上に全体の音量の行と、その下に畳んだ出力先の一覧を足した(Python 版の `MasterRow`・
//! `DeviceRow`・`_on_device`)。あわせて、開いた後の最初の取得で1回だけ組を見直す(`_regroup_after`)。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::audio::{AppInfo, Device, MASTER_KEY, Master, sort_apps};
use crate::audio_worker::{AudioService, CommandStatus, ERR_UNKNOWN, Op, PollKind, RETURN_NOTE};
use crate::pane_view::{ROW_GAP, row_height, status_height};

pub const SLIDE_IN: Duration = Duration::from_millis(160);
pub const SLIDE_OUT: Duration = Duration::from_millis(130);
/// 入ったカーソルが出てから閉じるまで(SPEC §3)。
pub const LEAVE_CLOSE: Duration = Duration::from_millis(400);
/// マウスで開いて、まだ入っていない間の猶予(SPEC §3)。
pub const ENTER_GRACE: Duration = Duration::from_millis(2500);
/// 開いている間、状態を取り直す間隔。
pub const REFRESH: Duration = Duration::from_secs(1);
/// ←→ の1回ぶん(%)。
pub const KEY_STEP: i32 = 5;
/// 結果がこれだけ届かなければ「変更を確認中です」を出す。短い正常な操作では点滅させない(SPEC §4)。
pub const PENDING_NOTE_DELAY: Duration = Duration::from_millis(200);
/// 行の知らせを出しておく長さ(Python 版の NOTE_MS)。
pub const NOTE_SHOW: Duration = Duration::from_secs(8);
pub const WAITING_NOTE: &str = "変更を確認中です";
pub const LOADING_NOTE: &str = "音声の状態を取得中です";
pub const NO_OUTPUT_NOTE: &str = "利用できる出力機器がありません";
/// 「鳴っていない」組の見出しの行(Python 版の GROUP_KEY)。
pub const GROUP_KEY: &str = "group:silent";
pub const GROUP_LABEL: &str = "音声プロセス(無音/停止)";
/// 畳んだ組の中で鳴り始めた行の印(開いている間は並べ替えないので、印で知らせる)。
pub const PLAYING_BADGE: &str = "再生中";
pub const NO_WINDOW_NOTE: &str = "前に出せる窓が見つかりません";
/// 行の上のホイール1目盛り(120)ぶん(%)。
pub const WHEEL_STEP: i32 = 2;
/// ホイールの1目盛り(Windows の WHEEL_DELTA)。
pub const WHEEL_NOTCH: i32 = 120;
/// メーターを更新する間隔(Python 版の METER_MS)。
pub const METER_INTERVAL: Duration = Duration::from_millis(50);
/// 出力先の一覧の行の key の頭(`dev:` + 機器 ID)。
pub const DEV_PREFIX: &str = "dev:";
/// 「Windows のサウンド設定を開く」の行(非公開の切り替えが壊れたときの逃げ道)。
pub const SOUND_SETTINGS_KEY: &str = "dev:*settings";
pub const SOUND_SETTINGS_LABEL: &str = "Windows のサウンド設定を開く";
pub const SOUND_SETTINGS_URL: &str = "ms-settings:sound";
/// 全体の音量の行の印(押すか Enter で、出力先の一覧を開く/畳む)。
pub const DEVICES_CLOSED_BADGE: &str = "\u{25B8} 出力先";
pub const DEVICES_OPEN_BADGE: &str = "\u{25BE} 出力先";
/// 切り替えに失敗したときに、知らせの後ろへ足す案内。
pub const DEVICE_FAIL_HINT: &str = "。「Windows のサウンド設定を開く」からも切り替えられます";
/// 出力先を切り替える前にソロを解いたとき、上の段に出す(ソロが解けたときだけ)。
pub const UNSOLO_FOR_DEVICE_NOTE: &str = "出力先を切り替えるので、ソロを解きました";
/// ソロ中に既定の出力先が替わって、ソロを解いたとき(段階2d)。
pub const ENDPOINT_UNSOLO_NOTE: &str = "出力先が替わったので、ソロを解きました";
/// メーターの棒が点く値。ピークは振幅なので低めから(Python 版の METER_THRESHOLDS)。
pub const METER_THRESHOLDS: [f32; 4] = [0.02, 0.12, 0.3, 0.55];
/// 1回の更新で下がる量。上がるときはすぐ、落ちるときはゆっくり。
pub const METER_FALL: f32 = 0.06;

/// 点いている棒の数。
pub fn lit(level: f32) -> usize {
    METER_THRESHOLDS.iter().filter(|t| level >= **t).count()
}

/// 行への操作の種類。同じ行・同じ種類の最新の要求だけを見る(Python 版の `_audio_latest` の鍵)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpKind {
    Volume,
    Mute,
    /// タブへの命令(拡張から返事が来る)。
    Tab,
    /// 出力先の切り替え(行は全体の音量の行)。
    Device,
    /// ソロ(段階2b)。同じ行のソロをもう一度頼むと、ワーカーが解く。
    Solo,
    /// ソロを解く。
    Unsolo,
}

/// 結果を待っている要求(同じ行・同じ種類の最新のもの)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Waiting {
    id: u64,
    /// ミュートなら頼んだ値(続けて押したとき、次はこの逆を頼む)。
    mute: bool,
    /// この時刻を過ぎてもまだ待っていたら「変更を確認中です」を出す。出したら None。
    note_at: Option<Instant>,
}

/// 行の下に出す知らせ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowNote {
    pub text: String,
    /// どの要求の知らせか。古い結果で、別の操作の知らせを消さないために持つ。
    owner: (OpKind, u64),
    until: Instant,
}

impl RowNote {
    /// どの要求の知らせか。
    pub fn owner(&self) -> (OpKind, u64) {
        self.owner
    }
}

/// どう開いたか(SPEC §2・§3)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// ホットキー・トレイ: 前面に出てキーで操作できる。
    Key,
    /// マウス・`--toggle`: フォーカスを奪わない。
    Mouse,
}

/// ペインが受けるキー。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Escape,
    M,
    P,
    /// ソロ(段階2b)。
    S,
    /// 再生/一時停止。
    Space,
    /// タブへ移動。
    Enter,
    /// タブの行を畳む・開く。
    Tab,
}

/// 窓の側にやってもらうこと。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// 窓を出す(マウスのときはフォーカスを奪わない形で)。
    Show(Mode),
    /// 前面に出してキーを受ける(ホットキーを受けた直後なので、前面に出る権利がある)。
    Activate,
    /// 窓を隠す(滑り出しが終わった)。
    Hide,
    /// 描き直す。
    Redraw,
    /// その行のアプリの窓を前に出す(Enter)。結果は `front_result` で返す。
    Front(usize),
    /// Windows のサウンド設定を開く(出力先の一覧の最後の行)。
    OpenSoundSettings,
}

/// 音声の窓口。本番は `AudioService`、テストは偽物。
pub trait AudioPort {
    fn apps(&self) -> &[AppInfo];
    /// 命令を積み、要求 ID を返す。
    fn request(&mut self, op: Op, key: &str) -> u64;
    fn poll_state(&mut self);
    /// 最初の取得が済んだか。
    fn ready(&self) -> bool;
    /// 音声のエラー(無ければ空)。
    fn error(&self) -> &str;
    /// 既定の出力先があるか。
    fn has_output(&self) -> bool;
    /// ピークの取り直しを頼む(結果はあとで `peak` に入る)。
    fn poll_peaks(&mut self) {}
    /// 行のいまのピーク(0〜1)。分からなければ 0。
    fn peak(&self, _key: &str) -> f32 {
        0.0
    }
    /// 既定の出力機器の全体の音量。出力機器が無ければ None(段階2a)。
    fn master(&self) -> Option<&Master> {
        None
    }
    /// 全体のピーク(0〜1)。
    fn master_peak(&self) -> f32 {
        0.0
    }
    /// 出力機器の一覧(最後に読めたもの)。
    fn devices(&self) -> &[Device] {
        &[]
    }
    /// 今より後に始まる状態の取得を頼み、境の番号を返す(開いた後の最初の取得で組を見直すため)。
    /// 境の分からない窓口(テストの同期の偽物)は None: 見直さない。
    fn poll_state_after_now(&mut self) -> Option<u64> {
        self.poll_state();
        None
    }
    /// 今より後に始まる出力機器の一覧の取得を頼む。
    fn poll_devices_after_now(&mut self) {}
    /// 最後に反映した状態を取った要求の番号。
    fn frame_request(&self) -> u64 {
        0
    }
    /// ソロ中の行の key(段階2b)。
    fn solo_key(&self) -> Option<&str> {
        None
    }
    /// 戻す途中の知らせ(段階2c・2d で中身が増える)。
    fn restore_note(&self) -> &str {
        ""
    }
    /// ソロを始めた出力先(ソロ中でなければ空。段階2d)。
    fn solo_endpoint(&self) -> &str {
        ""
    }
    /// ソロの世代(段階2d)。
    fn solo_generation(&self) -> u64 {
        0
    }
    /// いまの既定の出力先(無ければ空。段階2d)。
    fn endpoint(&self) -> &str {
        ""
    }
}

impl AudioPort for AudioService {
    fn apps(&self) -> &[AppInfo] {
        AudioService::apps(self)
    }

    fn request(&mut self, op: Op, key: &str) -> u64 {
        AudioService::request(self, op, key)
    }

    fn poll_state(&mut self) {
        self.poll(PollKind::State);
    }

    fn ready(&self) -> bool {
        self.is_ready()
    }

    fn error(&self) -> &str {
        AudioService::error(self)
    }

    fn has_output(&self) -> bool {
        !self.frame().endpoint.is_empty()
    }

    fn poll_peaks(&mut self) {
        self.poll(PollKind::Peaks);
    }

    fn peak(&self, key: &str) -> f32 {
        self.peaks().0.get(key).copied().unwrap_or(0.0)
    }

    fn master(&self) -> Option<&Master> {
        AudioService::master(self)
    }

    fn master_peak(&self) -> f32 {
        self.peaks().1
    }

    fn devices(&self) -> &[Device] {
        AudioService::devices(self)
    }

    fn poll_state_after_now(&mut self) -> Option<u64> {
        Some(self.poll_after_now(PollKind::State))
    }

    fn poll_devices_after_now(&mut self) {
        self.poll_after_now(PollKind::Devices);
    }

    fn frame_request(&self) -> u64 {
        AudioService::frame_request(self)
    }

    fn solo_key(&self) -> Option<&str> {
        AudioService::solo_key(self)
    }

    fn restore_note(&self) -> &str {
        &self.solo().restore_note
    }

    fn solo_endpoint(&self) -> &str {
        &self.solo().endpoint
    }

    fn solo_generation(&self) -> u64 {
        self.solo().generation
    }

    fn endpoint(&self) -> &str {
        &self.frame().endpoint
    }
}

/// 上の段に出す文(Python 版の `_update_audio_note`)。取得中・読めなかった・本当に出力機器が無い、を分ける。
pub fn status_text(ready: bool, error: &str, has_output: bool) -> String {
    if !error.is_empty() {
        error.to_owned()
    } else if !ready {
        LOADING_NOTE.to_owned()
    } else if !has_output {
        NO_OUTPUT_NOTE.to_owned()
    } else {
        String::new()
    }
}

/// 画面の1行。
#[derive(Debug, Clone, PartialEq)]
pub struct PaneRow {
    pub key: String,
    pub name: String,
    /// 0〜100(%)。
    pub volume: i32,
    pub muted: bool,
    pub active: bool,
    pub is_system: bool,
    /// exe のフルパス(ブラウザの見分けと、タブへ移動するときの前面の許可に使う)。
    pub exe: String,
    /// SMTC の出所の名前と突き合わせる名前(小文字。段階1e-3)。
    pub ids: std::collections::BTreeSet<String>,
    /// 音声が見つからない(アプリが終わったかも)。行は残し、操作は受け付けない。
    pub gone: bool,
    /// 行の下の知らせ(「変更を確認中です」・失敗)。
    pub note: Option<RowNote>,
    /// メーターの見せている値(0〜1)。
    pub level: f32,
    /// 細かく回るホイールの、まだ1目盛りに満たない分。
    wheel_acc: i32,
    /// タブの行なら、そのタブの最新の状態など(段階1c-2)。アプリの行は None。
    pub tab: Option<tabs::TabRow>,
    /// 再生バー(段階1d。操作できる動画のあるタブの行)。無ければ出さない。
    pub play: Option<playback::PlayRow>,
    /// 「鳴っていない」組の見出しの行(段階1e-1)。
    pub is_group: bool,
    /// 「鳴っていない」組の中の行(組を畳むと隠れる)。
    pub silent: bool,
    /// 出力先の一覧の行なら、それがいまの出力先か(段階2a)。ほかの行は None。
    pub device: Option<bool>,
    /// 全体の音量の行で、出力先の一覧を開いているか(印の ▸/▾)。
    pub devices_open: bool,
    /// ソロ中に黙っている行(薄く描く。見た目だけで、操作はできるまま。段階2b)。
    pub dimmed: bool,
}

impl PaneRow {
    fn from_app(app: &AppInfo) -> Self {
        PaneRow {
            key: app.key.clone(),
            name: app.name.clone(),
            volume: percent(app.volume),
            muted: app.muted,
            active: app.active,
            is_system: app.is_system,
            exe: app.exe.clone(),
            ids: app.ids.clone(),
            gone: false,
            note: None,
            level: 0.0,
            wheel_acc: 0,
            tab: None,
            play: None,
            is_group: false,
            silent: false,
            device: None,
            devices_open: false,
            dimmed: false,
        }
    }

    /// 全体の音量の行(名前は出力機器の名前)。
    fn from_master(m: &Master) -> Self {
        PaneRow::from_app(&AppInfo {
            key: MASTER_KEY.to_owned(),
            name: m.device_name.clone(),
            exe: String::new(),
            volume: m.volume,
            muted: m.muted,
            active: true,
            session_count: 1,
            is_system: false,
            ids: Default::default(),
        })
    }

    /// 出力先の一覧の1行(`current` はいまの出力先)。
    fn device_row(key: String, name: &str, current: bool) -> Self {
        let mut row = PaneRow::from_app(&AppInfo {
            key,
            name: name.to_owned(),
            exe: String::new(),
            volume: 0.0,
            muted: false,
            active: false,
            session_count: 0,
            is_system: false,
            ids: Default::default(),
        });
        row.device = Some(current);
        row
    }

    pub fn is_master(&self) -> bool {
        self.key == MASTER_KEY
    }

    /// 出力先の一覧の行(サウンド設定の行を含む)。
    pub fn is_device(&self) -> bool {
        self.device.is_some()
    }

    /// 組の見出しの行(数は開いたときに決めて、開いている間は変えない)。
    fn group_header(count: usize) -> Self {
        let mut row = PaneRow::from_app(&AppInfo {
            key: GROUP_KEY.to_owned(),
            name: format!("{GROUP_LABEL} ({count})"),
            exe: String::new(),
            volume: 0.0,
            muted: false,
            active: false,
            session_count: 0,
            is_system: false,
            ids: Default::default(),
        });
        row.is_group = true;
        row
    }

    pub fn is_tab(&self) -> bool {
        self.tab.is_some()
    }

    /// 音量のつまみを動かせるか。タブは、操作できる動画があって、休止中でないときだけ。
    pub fn volume_usable(&self) -> bool {
        !self.gone
            && !self.is_group
            && !self.is_device()
            && self
                .tab
                .as_ref()
                .is_none_or(|t| t.info.target.is_some() && !t.info.discarded)
    }

    /// 見出しの印(「終了」「状態未取得」「休止中」「凍結中」「保護」)。
    pub fn badge(&self) -> Option<&'static str> {
        match &self.tab {
            // 全体の音量の行は、出力機器が抜かれても「出力先」の印のまま(Python 版と同じ)。
            None if self.is_master() => Some(if self.devices_open {
                DEVICES_OPEN_BADGE
            } else {
                DEVICES_CLOSED_BADGE
            }),
            None if self.key == tabs::BROWSER_SYNTHETIC_KEY
                || self.is_group
                || self.is_device() =>
            {
                None // 仮の親・見出し・出力先の一覧は印を出さない
            }
            None if self.gone => Some(crate::pane_view::GONE_BADGE),
            // 畳んだ組の中で鳴り始めた(開いている間は並べ替えないので、印で知らせる)
            None => (self.silent && self.active).then_some(PLAYING_BADGE),
            Some(_) if self.gone => Some(tabs::TAB_GONE_BADGE),
            Some(t) if t.info.discarded => Some("休止中"),
            Some(t) if t.info.frozen => Some("凍結中"),
            Some(t) if t.info.kept => Some("保護"),
            Some(_) => None,
        }
    }
}

fn percent(volume: f32) -> i32 {
    (volume * 100.0).round().clamp(0.0, 100.0) as i32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Closed,
    Opening(Instant),
    Open,
    Closing(Instant),
}

pub struct Pane {
    pub rows: Vec<PaneRow>,
    /// 鳴っている組の終わり(新しく現れたアプリはここへ入れる)。
    loud_end: usize,
    pub sel: usize,
    phase: Phase,
    pub mode: Mode,
    pub pinned: bool,
    /// カーソルが一度でも入ったか。
    entered: bool,
    /// キーで開いて、一度でも前面になったか。
    was_active: bool,
    leave_at: Option<Instant>,
    grace_at: Option<Instant>,
    next_refresh: Option<Instant>,
    /// 次にメーターを更新する時刻(開いている間だけ)。
    next_meter: Option<Instant>,
    /// スライダーを掴んでいる行の key。掴んでいる間は閉じない。
    dragging: Option<String>,
    /// 結果を待っている要求((種類, 行) → 最新の要求)。音量は、待っている間は届いた値で上書きしない。
    waiting: HashMap<(OpKind, String), Waiting>,
    /// 一覧のスクロール位置。
    pub scroll: i32,
    /// 一覧に使える高さ(論理ピクセル。上の段の文を出す前の高さ)。
    pub viewport_h: i32,
    /// 上の段の文(「取得中」・エラーなど)。空なら出さない。
    pub status: String,
    /// タブ(拡張から届いた最新の一覧)と、その行の扱い(段階1c-2)。
    tabs: tabs::TabsState,
    /// 最後に受け取った時刻(描くときの再生位置の見込みに使う)。
    clock: Instant,
    /// SMTC の読み取りと、アプリの行との結び付け(段階1e-3)。
    media: media::MediaState,
    /// 「鳴っていない」組を開いているか。開くときは、最後に開いた/畳んだ状態(設定に覚える)で始める。
    pub group_open: bool,
    remember_group_open: bool,
    /// 組を開いた/畳んだ(窓の側が設定に書く)。
    group_toggled: Option<bool>,
    /// シークバーを掴んでいる行の key。掴んでいる間は閉じない。
    seek_dragging: Option<String>,
    /// 出力先の一覧を開いているか(開くたびに畳んで始める)。
    pub devices_open: bool,
    /// 最後に受け取った全体の音量と出力機器の一覧(窓口の写し。`take_audio` で取る)。
    master: Option<Master>,
    devices: Vec<Device>,
    /// いま一覧の行にしている出力機器(変わったら行を作り直す)。
    shown_devices: Vec<Device>,
    /// 開いた時点の要求の番号。これより後の要求で取った値が来たら、1回だけ組を見直す(Python 版の `_regroup_after`)。
    regroup_after: Option<u64>,
    /// 開いたときの組((鳴っている key, 鳴っていない key))。見直しで同じなら作り直さない。
    built_groups: (Vec<String>, Vec<String>),
    /// ソロ中の行の key(窓口の写し。ペインを閉じても続く。段階2b)。
    pub solo_key: Option<String>,
    /// 結果を待っているソロ・解除の要求(最新でないものも含む。Python 版の `_audio_pending` のソロの分)。
    solo_ops: HashMap<u64, OpKind>,
    /// ソロの結果待ちの間に選ばれた出力先の行の key。結果が出てから判断し直す(11/21 査読 R2・11/24 F1)。
    device_waiting: Option<String>,
    /// 「出力先を切り替えるので、ソロを解きました」(ソロが解けたときだけ上の段に出す。閉じると消す)。
    endpoint_note: String,
    /// 出力先の変化で解いた(世代, 新しい出力先)。同じ変化で何度も解かない(解けなくても頼み直さない)。
    endpoint_unsolo: Option<(u64, String)>,
    /// 出力先から戻した知らせを一度見せた。
    return_note_seen: bool,
    /// タブ単位の例外(段階2e)。
    tab_solo: tab_solo::TabSolo,
    /// 窓口の写し: ソロの世代・ソロを始めた出力先・いまの出力先(段階2e)。
    solo_generation: u64,
    solo_ep: String,
    cur_ep: String,
    /// タブの例外を止めたあとの続きを、次に送るときに実行する。
    run_next_later: bool,
    /// 終了の前のタブの戻しが済んだ(段階2f)。
    quit_ready: bool,
}

impl Default for Pane {
    fn default() -> Self {
        Self::new()
    }
}

impl Pane {
    pub fn new() -> Self {
        Pane {
            rows: Vec::new(),
            loud_end: 0,
            sel: 0,
            phase: Phase::Closed,
            mode: Mode::Key,
            pinned: false,
            entered: false,
            was_active: false,
            leave_at: None,
            grace_at: None,
            next_refresh: None,
            next_meter: None,
            dragging: None,
            waiting: HashMap::new(),
            scroll: 0,
            viewport_h: i32::MAX,
            status: String::new(),
            tabs: tabs::TabsState::default(),
            clock: Instant::now(),
            seek_dragging: None,
            media: media::MediaState::default(),
            group_open: false,
            remember_group_open: false,
            group_toggled: None,
            devices_open: false,
            master: None,
            devices: Vec::new(),
            shown_devices: Vec::new(),
            regroup_after: None,
            built_groups: (Vec::new(), Vec::new()),
            solo_key: None,
            solo_ops: HashMap::new(),
            device_waiting: None,
            endpoint_note: String::new(),
            endpoint_unsolo: None,
            return_note_seen: false,
            tab_solo: tab_solo::TabSolo::default(),
            solo_generation: 0,
            solo_ep: String::new(),
            cur_ep: String::new(),
            run_next_later: false,
            quit_ready: false,
        }
    }

    /// 上の段の文(Python 版の `_update_audio_note`): 取得中・エラー・出力機器なし、ソロを解いた知らせ、戻す途中の知らせ。
    fn compose_status(&mut self, port: &dyn AudioPort) -> String {
        let mut parts = vec![status_text(port.ready(), port.error(), port.has_output())];
        parts.push(self.tab_solo.error.clone());
        if !self.endpoint_note.is_empty() && port.solo_key().is_none() {
            parts.push(self.endpoint_note.clone());
        }
        let mut restore = port.restore_note().to_owned();
        if !restore.contains(RETURN_NOTE) {
            self.return_note_seen = false; // 次に出たときは、また見せる
        } else if self.return_note_seen {
            // 成功の知らせは、次の M かソロまでワーカーに残る。一度見せたら出し続けない(ほかの知らせは残す)。
            restore = restore
                .split(" / ")
                .filter(|p| *p != RETURN_NOTE)
                .collect::<Vec<_>>()
                .join(" / ");
        }
        parts.push(restore);
        parts.retain(|p| !p.is_empty());
        parts.join("\n")
    }

    /// その行でソロを使えるか: アプリの行だけ(システム音・全体・一覧・見出し・タブ・仮の親には付けない)。
    pub fn solo_usable(&self, index: usize) -> bool {
        self.rows.get(index).is_some_and(|r| {
            !r.is_system
                && !r.is_master()
                && !r.is_device()
                && !r.is_group
                && !r.is_tab()
                && r.key != tabs::BROWSER_SYNTHETIC_KEY
        })
    }

    /// その行のソロのボタンを、押した状態で描くか。
    pub fn is_solo(&self, index: usize) -> bool {
        self.rows
            .get(index)
            .is_some_and(|r| self.solo_key.as_deref() == Some(r.key.as_str()))
    }

    fn solo_pending(&self) -> bool {
        !self.solo_ops.is_empty()
    }

    /// その行だけを鳴らす(S・ソロのボタン)。もう一度で戻す。ソロ中に別の行なら、ワーカーが戻してから付け替える。
    pub fn toggle_solo(
        &mut self,
        index: usize,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Vec<Effect> {
        if !self.solo_usable(index) || self.rows[index].gone {
            return Vec::new();
        }
        self.endpoint_note.clear();
        let key = self.rows[index].key.clone();
        if self.tab_solo.phase != tab_solo::TabSoloPhase::Idle {
            // タブの例外を止めて(タブのミュートを戻して)から、ソロを付け替える・解く
            self.stop_tab_solo(Some(tab_solo::Next::Solo(key)));
            return vec![Effect::Redraw];
        }
        let id = port.request(Op::Solo, &key);
        self.solo_ops.insert(id, OpKind::Solo);
        self.remember(OpKind::Solo, key, id, false, now);
        vec![Effect::Redraw]
    }

    /// ソロ中に既定の出力先が替わったら、S を押したときと同じ道でソロを解く(11/21 ユーザー決定 b。Python 版の
    /// `_unsolo_if_endpoint_changed`)。新しい出力先のセッションは黙らせていないので、ソロを続けたように見せない。
    /// 出力機器が1つも無い間は、行き先が決まるまで待つ(同じ機器に戻ればソロのまま)。
    /// 同じ変化(世代と新しい出力先)では1回だけ頼む。解けなくても、取得のたびに頼み直さない。
    fn unsolo_if_endpoint_changed(&mut self, port: &mut dyn AudioPort) {
        if port.solo_key().is_none() {
            return;
        }
        let (start, now) = (port.solo_endpoint(), port.endpoint());
        if start.is_empty() || now.is_empty() || start == now {
            return;
        }
        let mark = (port.solo_generation(), now.to_owned());
        if self.endpoint_unsolo.as_ref() == Some(&mark) {
            return;
        }
        self.endpoint_unsolo = Some(mark);
        self.endpoint_note = ENDPOINT_UNSOLO_NOTE.to_owned();
        self.unsolo(port, self.clock);
    }

    /// ソロを解く(ソロ中でなければ、ワーカーは何もしない)。
    pub fn unsolo(&mut self, port: &mut dyn AudioPort, now: Instant) {
        if self.tab_solo.phase != tab_solo::TabSoloPhase::Idle {
            self.stop_tab_solo(Some(tab_solo::Next::Unsolo));
            return;
        }
        let key = self.solo_key.clone().unwrap_or_default();
        let id = port.request(Op::Unsolo, &key);
        self.solo_ops.insert(id, OpKind::Unsolo);
        self.remember(OpKind::Unsolo, key, id, false, now);
    }

    /// ソロ中は、ソロの行以外でミュートの行を薄くする(11/19 ユーザー指示)。ソロ中に手で解除した行・あとから
    /// 鳴り始めたアプリは本当に鳴っているので薄くしない。タブの行は、親のブラウザが黙っていれば一緒に薄くする。
    fn apply_solo_look(&mut self) {
        let solo = self.solo_key.clone();
        let mut browser_quiet = false;
        for row in &mut self.rows {
            let app_row = !row.is_master() && !row.is_device() && !row.is_group;
            row.dimmed = match &solo {
                None => false,
                Some(s) if *s == row.key => false,
                Some(_) if row.is_tab() => browser_quiet || row.muted,
                Some(_) => app_row && row.muted,
            };
            if !row.is_tab() {
                // 続くタブの行の親(ブラウザ自身がソロの行なら、タブは薄くしない)
                browser_quiet = solo.as_deref() != Some(row.key.as_str()) && row.muted;
            }
        }
    }

    /// 窓口から、全体の音量と出力機器の一覧の写しを取る。
    /// 窓口から、ソロの状態の写しを取る(段階2e)。
    fn sync_solo_state(&mut self, port: &dyn AudioPort) {
        self.solo_key = port.solo_key().map(str::to_owned);
        self.solo_generation = port.solo_generation();
        self.solo_ep = port.solo_endpoint().to_owned();
        self.cur_ep = port.endpoint().to_owned();
    }

    fn take_audio(&mut self, port: &dyn AudioPort) {
        self.sync_solo_state(port);
        self.master = port.master().cloned();
        self.devices = port.devices().to_vec();
        self.solo_key = port.solo_key().map(str::to_owned);
    }

    /// 開いた後の最初の取得を待っているか(テスト用)。
    pub fn regroup_pending(&self) -> bool {
        self.regroup_after.is_some()
    }

    pub fn order(&self) -> Vec<&str> {
        self.rows.iter().map(|r| r.key.as_str()).collect()
    }

    /// 開いている(閉じる滑りの途中は含まない)。
    pub fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Opening(_) | Phase::Open)
    }

    /// 閉じる滑りの途中。
    pub fn is_closing(&self) -> bool {
        matches!(self.phase, Phase::Closing(_))
    }

    /// 窓が出ている(滑りの途中を含む)。
    pub fn is_visible(&self) -> bool {
        self.phase != Phase::Closed
    }

    pub fn is_animating(&self) -> bool {
        matches!(self.phase, Phase::Opening(_) | Phase::Closing(_))
    }

    /// 音量のつまみかシークバーを掴んでいる。掴んでいる間は閉じない(SPEC §3)。
    pub fn is_dragging(&self) -> bool {
        self.dragging.is_some() || self.seek_dragging.is_some()
    }

    /// 板の見えている割合(0〜1)。開くときは速く出て減速、閉じるときはゆっくり始めて加速(Qt の OutCubic / InCubic)。
    pub fn slide_visible(&self, now: Instant) -> f32 {
        match self.phase {
            Phase::Closed => 0.0,
            Phase::Open => 1.0,
            Phase::Opening(since) => {
                let t = progress(now, since, SLIDE_IN);
                1.0 - (1.0 - t).powi(3)
            }
            Phase::Closing(since) => {
                let t = progress(now, since, SLIDE_OUT);
                1.0 - t.powi(3)
            }
        }
    }

    /// 開く。開くときだけ並べ直す(開いている間は並べ替えない: SPEC §4)。
    pub fn open(&mut self, mode: Mode, port: &mut dyn AudioPort, now: Instant) -> Vec<Effect> {
        self.clock = now;
        self.seek_dragging = None;
        // 閉じている間の古い SMTC の読み取りは出さない(開いた直後に読み直したものが届くまで待つ)。
        self.forget_media();
        self.status = self.compose_status(port);
        self.take_audio(port);
        self.rebuild(port.apps());
        self.phase = Phase::Opening(now);
        self.mode = mode;
        self.entered = false;
        self.was_active = false;
        self.leave_at = None;
        self.dragging = None;
        self.grace_at = (mode == Mode::Mouse).then(|| now + ENTER_GRACE);
        // 1秒ごとの取り直しを待たずに、開いた後の値を取る。閉じている間は取り直していないので、開いた瞬間の
        // 並びは古いことがある(11/21 PC-A: 再生を始めた mpv が「音声プロセス(無音/停止)」に入っていた)。
        // 開く前に始まった取得の結果では見直さない(R3)。
        self.regroup_after = port.poll_state_after_now();
        // 出力先の一覧も取り直す。既定の出力先が変わらないまま機器がつながったとき(起動後に Bluetooth
        // イヤホンが自動接続した: 11/25 ユーザー報告)は、ほかに取り直すきっかけが無い。
        port.poll_devices_after_now();
        self.next_refresh = Some(now + REFRESH);
        self.next_meter = Some(now + METER_INTERVAL);
        let mut effects = vec![Effect::Show(mode), Effect::Redraw];
        if mode == Mode::Key {
            effects.push(Effect::Activate);
        }
        effects
    }

    /// 鳴っているもの → 「音声プロセス(無音/停止) (N)」の見出しの下に畳んだもの → システム音(Python 版の
    /// `_partition`)。タブの行があるブラウザは、音声セッションが止まっていても上に置く(タブを畳みの中に隠さない)。
    fn rebuild(&mut self, apps: &[AppInfo]) {
        let (loud, silent, system) = self.partition(apps);
        self.built_groups = (
            loud.iter().map(|a| a.key.clone()).collect(),
            silent.iter().map(|a| a.key.clone()).collect(),
        );
        // 一番上に全体の音量の行と、その下に畳んだ出力先の一覧。出力機器が無ければ出さない。
        self.devices_open = false;
        let mut rows = self.master_rows();
        let first_app = rows.len();
        rows.extend(loud.iter().map(PaneRow::from_app));
        self.loud_end = rows.len();
        if !silent.is_empty() {
            rows.push(PaneRow::group_header(silent.len()));
            rows.extend(silent.iter().map(|a| {
                let mut row = PaneRow::from_app(a);
                row.silent = true;
                row
            }));
        }
        rows.extend(system.iter().map(PaneRow::from_app));
        self.rows = rows;
        self.group_open = self.remember_group_open;
        // 最初に選ぶのは一番上のアプリ(全体の行は ↑ で選べる)。
        self.sel = if first_app < self.rows.len() {
            first_app
        } else {
            0
        };
        self.scroll = 0;
        // タブはブラウザの行の下に、窓とタブの並び順で入れる(新しく作る行なので、時刻は使わない)。
        self.sync_tab_rows(Instant::now());
        self.apply_solo_look();
        if self.is_hidden(self.sel) {
            self.move_selection(1);
        }
    }

    /// 鳴っている・鳴っていない・システム音に分ける(Python 版の `_partition`)。組の中は名前順。
    fn partition(&self, apps: &[AppInfo]) -> (Vec<AppInfo>, Vec<AppInfo>, Vec<AppInfo>) {
        let mut apps = apps.to_vec();
        sort_apps(&mut apps);
        let has_tabs = self.tabs_have_rows();
        let loud = |a: &AppInfo| {
            !a.is_system && (a.active || (has_tabs && tabs::is_browser(&a.name, &a.exe)))
        };
        let (system, rest): (Vec<AppInfo>, Vec<AppInfo>) =
            apps.into_iter().partition(|a| a.is_system);
        let (l, s) = rest.into_iter().partition(|a| loud(a));
        (l, s, system)
    }

    /// 全体の音量の行と、その下の出力先の一覧(最後に「Windows のサウンド設定を開く」)。出力機器が無ければ空。
    fn master_rows(&mut self) -> Vec<PaneRow> {
        let Some(m) = &self.master else {
            self.shown_devices.clear();
            return Vec::new();
        };
        let mut master = PaneRow::from_master(m);
        master.devices_open = self.devices_open;
        let mut rows = vec![master];
        rows.extend(self.device_rows());
        rows
    }

    fn device_rows(&mut self) -> Vec<PaneRow> {
        self.shown_devices = self.devices.clone();
        let mut rows: Vec<PaneRow> = self
            .devices
            .iter()
            .map(|d| PaneRow::device_row(format!("{DEV_PREFIX}{}", d.id), &d.name, d.is_default))
            .collect();
        rows.push(PaneRow::device_row(
            SOUND_SETTINGS_KEY.to_owned(),
            SOUND_SETTINGS_LABEL,
            false,
        ));
        rows
    }

    /// 行を `at` に入れる。選んでいる行と、鳴っている組の終わりはずらす。
    fn insert_rows(&mut self, at: usize, new: Vec<PaneRow>) {
        let n = new.len();
        if n == 0 {
            return;
        }
        if at <= self.loud_end {
            self.loud_end += n;
        }
        if at <= self.sel && !self.rows.is_empty() {
            self.sel += n;
        }
        self.rows.splice(at..at, new);
    }

    /// 全体の音量の行を、届いた値で直す。行が無くて出力機器が現れたら、一番上に足す。
    /// 機器の一覧が変わっていたら、一覧の行を作り直す(選んでいた行は、残っていればそのまま、無ければ全体の行)。
    fn sync_master_rows(&mut self) {
        let Some(at) = self.rows.iter().position(PaneRow::is_master) else {
            if self.master.is_some() {
                let rows = self.master_rows();
                self.insert_rows(0, rows);
            }
            return;
        };
        let held = self
            .waiting
            .contains_key(&(OpKind::Volume, MASTER_KEY.to_owned()))
            || self.dragging.as_deref() == Some(MASTER_KEY);
        let row = &mut self.rows[at];
        match &self.master {
            Some(m) => {
                row.gone = false;
                row.name = m.device_name.clone();
                row.muted = m.muted;
                if !held {
                    row.volume = percent(m.volume);
                }
            }
            None => row.gone = true, // 出力機器が抜かれた
        }
        if self.devices == self.shown_devices {
            return;
        }
        let selected = self.rows.get(self.sel).map(|r| r.key.clone());
        let old: Vec<usize> = (0..self.rows.len())
            .filter(|i| self.rows[*i].is_device())
            .collect();
        for i in old.into_iter().rev() {
            self.rows.remove(i);
            if i < self.loud_end {
                self.loud_end -= 1;
            }
        }
        let rows = self.device_rows();
        let n = rows.len();
        self.rows.splice(at + 1..at + 1, rows);
        self.loud_end += n;
        self.sel = selected
            .and_then(|k| self.rows.iter().position(|r| r.key == k))
            .unwrap_or(at);
    }

    /// 出力先の一覧を開く/畳む(全体の行の Enter・名前を押す)。
    pub fn toggle_devices(&mut self) -> Vec<Effect> {
        let Some(at) = self.rows.iter().position(PaneRow::is_master) else {
            return Vec::new();
        };
        self.devices_open = !self.devices_open;
        self.rows[at].devices_open = self.devices_open;
        if self.is_hidden(self.sel) {
            self.move_selection(-1); // 隠れた行を選んだままにしない
        }
        self.clamp_scroll();
        self.ensure_visible();
        vec![Effect::Redraw]
    }

    /// 出力先の一覧の行を選んだ(Enter・クリック): その機器を既定にする。サウンド設定の行なら Windows の画面を開く。
    pub fn choose_device(
        &mut self,
        index: usize,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Vec<Effect> {
        let Some(row) = self.rows.get(index).filter(|r| r.is_device()) else {
            return Vec::new();
        };
        if row.key == SOUND_SETTINGS_KEY {
            let mut effects = vec![Effect::OpenSoundSettings];
            effects.extend(self.auto_close(now));
            return effects;
        }
        let key = row.key.clone();
        self.sel = index;
        self.choose_device_key(key, port, now)
    }

    /// その機器へ切り替える。ソロ中なら、先にソロを解いて、解けたときだけ切り替える
    /// (切り替えた後では、元の機器のセッションが終わっていてミュートを戻せない: 11/21 PC-A の D)。
    fn choose_device_key(
        &mut self,
        key: String,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Vec<Effect> {
        if self.tab_solo.phase != tab_solo::TabSoloPhase::Idle {
            self.stop_tab_solo(Some(tab_solo::Next::Device(key)));
            return vec![Effect::Redraw];
        }
        if self.solo_pending() {
            // ソロの開始・解除の結果がまだ届いていない。窓口のソロの状態は古いので、ここで切り替えると
            // ワーカーはソロ → 切り替えの順に実行し、解除を確かめないまま切り替わる(11/21 査読 R2)。
            // 選び直したら、最後の1件だけを残す(11/24 査読 F1: 先の選択と二重に送っていた)。
            self.device_waiting = Some(key);
            return vec![Effect::Redraw];
        }
        if port.solo_key().is_some() {
            self.endpoint_note = UNSOLO_FOR_DEVICE_NOTE.to_owned();
            self.device_waiting = Some(key);
            self.unsolo(port, now);
            return vec![Effect::Redraw];
        }
        let Some(id) = key.strip_prefix(DEV_PREFIX) else {
            return Vec::new();
        };
        let req = port.request(Op::Device(id.to_owned()), MASTER_KEY);
        self.remember(OpKind::Device, MASTER_KEY.to_owned(), req, false, now);
        vec![Effect::Redraw]
    }

    /// 閉じる(Esc・ホットキー・コマンド)。閉じたら固定も外れる。
    pub fn close(&mut self, now: Instant) -> Vec<Effect> {
        if !self.is_open() {
            return Vec::new();
        }
        self.endpoint_note.clear(); // 一度見せた知らせは、次に開いたときに残さない
        if self.status.contains(RETURN_NOTE) {
            self.return_note_seen = true; // 戻した知らせは見せた
        }
        self.pinned = false;
        self.phase = Phase::Closing(now);
        self.leave_at = None;
        self.grace_at = None;
        self.next_refresh = None;
        self.next_meter = None;
        self.dragging = None;
        self.seek_dragging = None;
        vec![Effect::Redraw]
    }

    /// 勝手に閉じる経路(カーソル・猶予・フォーカス・タブへ移動)は全部ここを通す。固定中は閉じない。
    /// タブへ移動の返事を待っている間も閉じない(ブラウザが前に出てフォーカスが外れても、結果を待つ)。
    fn auto_close(&mut self, now: Instant) -> Vec<Effect> {
        if self.pinned || self.tabs.activating {
            return Vec::new();
        }
        self.close(now)
    }

    /// ホットキー: 閉じていれば開く/マウスで開いていればキー操作へ/キーで開いていれば閉じる(SPEC §3)。
    pub fn toggle_hotkey(&mut self, port: &mut dyn AudioPort, now: Instant) -> Vec<Effect> {
        if !self.is_open() {
            self.open(Mode::Key, port, now)
        } else if self.mode == Mode::Mouse {
            self.mode = Mode::Key;
            self.grace_at = None;
            self.was_active = false;
            vec![Effect::Activate, Effect::Redraw]
        } else {
            self.close(now)
        }
    }

    /// コマンド(`--toggle`・2回目の起動)から: マウスで呼んだときと同じ形(SPEC §2)。
    pub fn toggle_mouse(&mut self, port: &mut dyn AudioPort, now: Instant) -> Vec<Effect> {
        if self.is_open() {
            self.close(now)
        } else {
            self.open(Mode::Mouse, port, now)
        }
    }

    pub fn set_pinned(&mut self, on: bool) -> Vec<Effect> {
        self.pinned = on;
        if on {
            self.leave_at = None;
            self.grace_at = None;
        }
        vec![Effect::Redraw]
    }

    /// 時間で起きること。`cursor_inside` は、いまカーソルが窓の中にあるか(窓の側が調べる)。
    pub fn tick(
        &mut self,
        now: Instant,
        cursor_inside: bool,
        port: &mut dyn AudioPort,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.clock = now;
        match self.phase {
            Phase::Opening(since) if now >= since + SLIDE_IN => {
                self.phase = Phase::Open;
                effects.push(Effect::Redraw);
            }
            Phase::Closing(since) if now >= since + SLIDE_OUT => {
                self.phase = Phase::Closed;
                effects.push(Effect::Hide);
                return effects;
            }
            Phase::Opening(_) | Phase::Closing(_) => effects.push(Effect::Redraw),
            _ => {}
        }
        if self.leave_at.is_some_and(|t| now >= t) {
            self.leave_at = None;
            if self.is_dragging() {
                self.leave_at = Some(now + LEAVE_CLOSE); // 掴んでいる間は閉じない
            } else if !cursor_inside {
                effects.extend(self.auto_close(now));
            }
        }
        if self.grace_at.is_some_and(|t| now >= t) {
            self.grace_at = None;
            if self.is_open() && self.mode == Mode::Mouse && !self.entered && !self.is_dragging() {
                if cursor_inside {
                    self.entered = true; // 入ったことが届かなかったが、中にいる
                } else {
                    effects.extend(self.auto_close(now));
                }
            }
        }
        if self.is_open() && self.next_refresh.is_some_and(|t| now >= t) {
            port.poll_state();
            self.next_refresh = Some(now + REFRESH);
        }
        if self.is_open() && self.next_meter.is_some_and(|t| now >= t) {
            self.next_meter = Some(now + METER_INTERVAL);
            if self.update_meters(port) {
                effects.push(Effect::Redraw);
            }
        }
        if self.tick_notes(now) {
            effects.push(Effect::Redraw);
        }
        self.flush_tab_volumes(now);
        self.tick_seeks(now);
        if self.is_open() && self.tick_playback(now) {
            effects.push(Effect::Redraw); // 再生位置の秒が進んだ
        }
        effects
    }

    /// メーターを1回進める(Python 版の `update_meters`)。ピークの取り直しを頼み、手元の最新の値で
    /// 棒を動かす。上がるときはすぐ、下がるときは1回に METER_FALL ずつ。消えた行は 0 へ落ちる。
    /// 点いている棒の数が変わった行があれば true(描き直しが要る)。
    pub fn update_meters(&mut self, port: &mut dyn AudioPort) -> bool {
        port.poll_peaks();
        let mut changed = false;
        for row in &mut self.rows {
            // タブごとの鳴っている量は Windows から取れない(タブの行はメーターを出さない)。
            let value = if row.gone || row.is_tab() || row.is_group || row.is_device() {
                0.0
            } else if row.is_master() {
                port.master_peak()
            } else {
                port.peak(&row.key)
            };
            let new = value.max(row.level - METER_FALL).max(0.0);
            changed |= lit(new) != lit(row.level);
            row.level = new;
        }
        changed
    }
    /// 200ms 待っても結果が来ない最新の要求に「変更を確認中です」を出し、出しておく時間が過ぎた知らせを消す。
    /// 変わったものがあれば true。
    fn tick_notes(&mut self, now: Instant) -> bool {
        let mut changed = false;
        let mut due: Vec<(OpKind, String, u64)> = Vec::new();
        for ((kind, key), w) in self.waiting.iter_mut() {
            if w.note_at.is_some_and(|t| now >= t) {
                w.note_at = None;
                due.push((*kind, key.clone(), w.id));
            }
        }
        due.sort_by_key(|(_, _, id)| *id);
        for (kind, key, id) in due {
            changed |= self.set_note(&key, WAITING_NOTE, (kind, id), now);
        }
        for row in &mut self.rows {
            if row.note.as_ref().is_some_and(|n| now >= n.until) {
                row.note = None;
                changed = true;
            }
        }
        if changed {
            self.clamp_scroll();
        }
        changed
    }

    /// 行に知らせを出す。行が無ければ false。
    fn set_note(&mut self, key: &str, text: &str, owner: (OpKind, u64), now: Instant) -> bool {
        let Some(row) = self.rows.iter_mut().find(|r| r.key == key) else {
            return false;
        };
        row.note = Some(RowNote {
            text: text.to_owned(),
            owner,
            until: now + NOTE_SHOW,
        });
        true
    }

    /// 次に tick を呼んでほしい時刻(滑りの途中なら、すぐ)。
    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        if self.is_animating() {
            return Some(now);
        }
        let notes = self.waiting.values().filter_map(|w| w.note_at);
        let shown = self
            .rows
            .iter()
            .filter_map(|r| r.note.as_ref().map(|n| n.until));
        [
            self.leave_at,
            self.grace_at,
            self.next_refresh,
            self.next_meter,
            self.tabs.send_at,
            self.tabs.seek_send_at,
        ]
        .into_iter()
        .flatten()
        .chain(notes)
        .chain(shown)
        .min()
    }

    pub fn mouse_enter(&mut self) {
        self.entered = true;
        self.leave_at = None;
        self.grace_at = None;
    }

    /// 一度入ってから出たら、0.4 秒後に閉じる(その間に戻れば取り消す)。
    pub fn mouse_leave(&mut self, now: Instant) {
        if self.entered && self.is_open() {
            self.leave_at = Some(now + LEAVE_CLOSE);
        }
    }

    /// 前面になった/外れた。キーで開いたときだけ、外れたら閉じる(マウスのときは前面にならない)。
    pub fn activation(&mut self, active: bool, now: Instant) -> Vec<Effect> {
        if self.mode != Mode::Key {
            return Vec::new();
        }
        if active {
            self.was_active = true;
            Vec::new()
        } else if self.was_active && self.is_open() && !self.is_dragging() {
            self.auto_close(now)
        } else {
            Vec::new()
        }
    }

    pub fn key(
        &mut self,
        key: Key,
        shift: bool,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Vec<Effect> {
        match key {
            Key::Escape => return self.close(now),
            // 見えている行だけをたどる(畳んだタブの行は飛ばす)。
            Key::Up => self.move_selection(-1),
            Key::Down => self.move_selection(1),
            // Shift+←→: 10秒シーク(段階1d)。
            Key::Left | Key::Right if shift => {
                let secs = if key == Key::Right {
                    playback::SEEK_KEY
                } else {
                    -playback::SEEK_KEY
                };
                self.seek_relative(self.sel, secs, now);
            }
            Key::Left | Key::Right => {
                let step = if key == Key::Right {
                    KEY_STEP
                } else {
                    -KEY_STEP
                };
                if let Some(row) = self.rows.get(self.sel)
                    && row.volume_usable()
                {
                    let value = (row.volume + step).clamp(0, 100);
                    self.set_volume(self.sel, value, port, now);
                }
            }
            Key::M => self.toggle_mute(self.sel, port, now),
            Key::P => return self.set_pinned(!self.pinned),
            Key::S => return self.toggle_solo(self.sel, port, now),
            Key::Space => return self.toggle_play(self.sel, now),
            Key::Enter => return self.enter(self.sel, port, now),
            Key::Tab => self.toggle_collapsed(),
        }
        vec![Effect::Redraw]
    }

    /// 行の上のホイール(Python 版の `AppRow.wheelEvent`)。1目盛り(120)で WHEEL_STEP%。
    /// 細かく回るホイールの分は、行ごとにためてから効かせる。消えた行では何もしない。
    pub fn wheel_row(
        &mut self,
        index: usize,
        delta: i32,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Vec<Effect> {
        let Some(row) = self.rows.get_mut(index) else {
            return Vec::new();
        };
        if !row.volume_usable() {
            return Vec::new();
        }
        row.wheel_acc += delta;
        let steps = row.wheel_acc / WHEEL_NOTCH; // 0 へ向けて切り捨て(Python の int() と同じ)
        if steps == 0 {
            return Vec::new();
        }
        row.wheel_acc -= steps * WHEEL_NOTCH;
        let value = (row.volume + steps * WHEEL_STEP).clamp(0, 100);
        self.set_volume(index, value, port, now);
        vec![Effect::Redraw]
    }

    /// Enter: 組の見出しなら開閉、タブの行ならタブへ移動、アプリの行ならそのアプリの窓を前に出す。
    /// 全体の音量の行なら出力先の一覧を開閉、一覧の行ならその機器へ切り替える(段階2a)。
    fn enter(&mut self, index: usize, port: &mut dyn AudioPort, now: Instant) -> Vec<Effect> {
        let Some(row) = self.rows.get(index) else {
            return Vec::new();
        };
        if row.is_group {
            return self.toggle_group();
        }
        if row.is_master() {
            return self.toggle_devices();
        }
        if row.is_device() {
            return self.choose_device(index, port, now);
        }
        if row.is_tab() {
            return self.activate_tab(index, now);
        }
        // システム音・仮の親・消えた行には、前に出す窓が無い。
        if row.gone || row.is_system || row.key == tabs::BROWSER_SYNTHETIC_KEY {
            return Vec::new();
        }
        vec![Effect::Front(index)]
    }

    /// 窓を前に出せたか(窓の側から)。出せたら閉じる(固定中は閉じない)。出せなければ行に知らせる。
    pub fn front_result(&mut self, index: usize, ok: bool, now: Instant) -> Vec<Effect> {
        if ok {
            return self.auto_close(now);
        }
        if let Some(key) = self.rows.get(index).map(|r| r.key.clone()) {
            self.set_note(&key, NO_WINDOW_NOTE, (OpKind::Tab, 0), now);
            self.clamp_scroll();
        }
        vec![Effect::Redraw]
    }

    /// 「鳴っていない」組を開く・畳む(見出しの Enter・クリック)。隠れた行を選んだままにしない。
    pub fn toggle_group(&mut self) -> Vec<Effect> {
        if !self.rows.iter().any(|r| r.is_group) {
            return Vec::new();
        }
        self.group_open = !self.group_open;
        self.remember_group_open = self.group_open;
        self.group_toggled = Some(self.group_open);
        if self.is_hidden(self.sel) {
            self.move_selection(-1);
        }
        self.clamp_scroll();
        self.ensure_visible();
        vec![Effect::Redraw]
    }

    /// 最後に開いた/畳んだ状態(設定から)。次に開くときは、この状態で始める。
    pub fn set_remember_group_open(&mut self, open: bool) {
        self.remember_group_open = open;
    }

    /// 組を開いた/畳んだ(設定に覚えるための知らせ)。取り出したら消える。
    pub fn take_group_toggled(&mut self) -> Option<bool> {
        self.group_toggled.take()
    }

    /// その行がいま見えていないか(畳んだタブの行・畳んだ組の中の行・畳んだ出力先の一覧)。
    pub fn is_hidden(&self, index: usize) -> bool {
        self.rows.get(index).is_some_and(|r| {
            (r.is_tab() && self.collapsed())
                || (r.silent && !self.group_open)
                || (r.is_device() && !self.devices_open)
        })
    }

    /// 行を選ぶ(クリック)。
    pub fn select(&mut self, index: usize) -> Vec<Effect> {
        if index < self.rows.len() {
            self.sel = index;
        }
        vec![Effect::Redraw]
    }

    /// 要求を覚える。同じ行・同じ種類の前の要求は「最新」でなくなる(その結果では表示を変えない)。
    fn remember(&mut self, kind: OpKind, key: String, id: u64, mute: bool, now: Instant) {
        let note_at = Some(now + PENDING_NOTE_DELAY);
        self.waiting
            .insert((kind, key), Waiting { id, mute, note_at });
    }

    /// 音量は、入れた値をすぐ表示する(結果を待つ間も、届いた古い値で戻さない)。タブの行は拡張へ。
    fn set_volume(&mut self, index: usize, value: i32, port: &mut dyn AudioPort, now: Instant) {
        if self.rows.get(index).is_some_and(PaneRow::is_tab) {
            self.set_tab_volume(index, value, now);
            return;
        }
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if row.gone || row.volume == value {
            return;
        }
        row.volume = value;
        let key = row.key.clone();
        let id = port.request(Op::Volume(value as f32 / 100.0), &key);
        self.remember(OpKind::Volume, key, id, false, now);
    }

    /// ミュートは、結果が届くまで成功の表示にしない(Python 版と同じ)。続けて押したら、
    /// 待っている要求の逆を頼む(押した順に、ミュート → 解除 と効く)。
    pub fn toggle_mute(&mut self, index: usize, port: &mut dyn AudioPort, now: Instant) {
        if self.rows.get(index).is_some_and(PaneRow::is_tab) {
            // ソロ中で、ブラウザが黙っていれば、そのタブだけを聞く(タブの例外。段階2e)
            self.sync_solo_state(port);
            let key = self.rows[index].key.clone();
            if !self.unmute_quiet_browser_for_tab(&key) {
                self.toggle_tab_mute(index);
            }
            return;
        }
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if row.gone || row.is_group || row.is_device() {
            return;
        }
        let key = row.key.clone();
        let current = self
            .waiting
            .get(&(OpKind::Mute, key.clone()))
            .map_or(row.muted, |w| w.mute);
        let target = !current;
        let id = port.request(Op::Mute(target), &key);
        self.remember(OpKind::Mute, key, id, target, now);
    }

    /// ミュートのボタンを押した。
    pub fn click_mute(
        &mut self,
        index: usize,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Vec<Effect> {
        self.toggle_mute(index, port, now);
        vec![Effect::Redraw]
    }

    /// 結果を待っている要求があるか。
    pub fn has_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// その行・その種類の、結果を待っている最新の要求の ID。
    pub fn waiting_id(&self, kind: OpKind, key: &str) -> Option<u64> {
        self.waiting.get(&(kind, key.to_owned())).map(|w| w.id)
    }

    /// スライダーを掴んだ。掴んだ位置の値にする。
    pub fn drag_start(
        &mut self,
        index: usize,
        value: i32,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Vec<Effect> {
        let Some(row) = self.rows.get(index) else {
            return Vec::new();
        };
        if !row.volume_usable() {
            return Vec::new();
        }
        self.dragging = Some(row.key.clone());
        self.grab_tab_target(index); // タブなら、掴んだときの動画へ送り続ける(SPEC §5)
        self.set_volume(index, value.clamp(0, 100), port, now);
        vec![Effect::Redraw]
    }

    pub fn drag_move(&mut self, value: i32, port: &mut dyn AudioPort, now: Instant) -> Vec<Effect> {
        let Some(key) = self.dragging.clone() else {
            return Vec::new();
        };
        if let Some(index) = self.rows.iter().position(|r| r.key == key) {
            self.set_volume(index, value.clamp(0, 100), port, now);
        }
        vec![Effect::Redraw]
    }

    pub fn drag_end(&mut self) -> Vec<Effect> {
        self.release_tab_target();
        self.dragging = None;
        vec![Effect::Redraw]
    }

    /// 掴んでいる行の位置(窓の側がスライダーの位置を探すのに使う)。
    pub fn dragging_index(&self) -> Option<usize> {
        let key = self.dragging.as_ref()?;
        self.rows.iter().position(|r| &r.key == key)
    }

    /// 届いた値で更新する。消えた行は残して `gone` にし、新しいアプリは鳴っている組の最後に足す。
    pub fn apply_apps(&mut self, apps: &[AppInfo]) -> Vec<Effect> {
        // タブの行と仮のブラウザの行しか無い = まだアプリの行が1つも無い(音声の準備ができる前に開いた)。
        let not_app = |r: &PaneRow| {
            r.is_tab()
                || r.is_group
                || r.is_master()
                || r.is_device()
                || r.key == tabs::BROWSER_SYNTHETIC_KEY
        };
        // 届いた値も空なら作り直さない(作り直すと、開いた出力先の一覧が1秒ごとに畳まれる)。
        if !apps.is_empty() && self.rows.iter().all(not_app) {
            // 音声の準備ができる前に開いた: 最初に届いた値は、開いたときと同じ並べ方にする
            // (全部を「新しく現れた = 鳴っている組」に入れない)。
            self.rebuild(apps);
            return vec![Effect::Redraw];
        }
        self.sync_master_rows();
        for row in &mut self.rows {
            // タブの行は拡張から、仮の親の行・組の見出しは操作しない(Python 版の refresh と同じ)。
            // 全体の音量の行と出力先の一覧は sync_master_rows で直した。
            if not_app(row) {
                continue;
            }
            match apps.iter().find(|a| a.key == row.key) {
                Some(app) => {
                    row.gone = false;
                    row.name = app.name.clone();
                    row.active = app.active;
                    // 音量は、結果を待っている間・掴んでいる間は、届いた値で上書きしない(入れた値を保つ)。
                    // ミュートは待っている間も本当の値を出す(結果が届くまで成功の表示にしない)。
                    let held = self
                        .waiting
                        .contains_key(&(OpKind::Volume, row.key.clone()))
                        || self.dragging.as_ref() == Some(&row.key);
                    if !held {
                        row.volume = percent(app.volume);
                    }
                    row.muted = app.muted;
                }
                None => row.gone = true,
            }
        }
        for app in apps {
            if self.rows.iter().any(|r| r.key == app.key) {
                continue;
            }
            // 音声セッションの無いブラウザに仮の親を作っていたら、その場所を引き継ぐ(タブの行はそのまま)。
            if self.replace_browser_parent(app) {
                continue;
            }
            // 新しく出てきたアプリは鳴り始めたもの → 鳴っている組の最後。システム音は一番下。
            let at = if app.is_system {
                self.rows.len()
            } else {
                self.loud_end
            };
            if !app.is_system {
                self.loud_end += 1;
            }
            self.rows.insert(at, PaneRow::from_app(app));
            if at <= self.sel && self.rows.len() > 1 {
                self.sel += 1; // 選んでいる行は変えない
            }
        }
        self.apply_solo_look();
        // 行が増えた・消えた: SMTC の結び付けも決め直す(Python 版の refresh の _apply_media)。
        self.apply_media(self.clock);
        vec![Effect::Redraw]
    }

    /// 音声の値かエラーが変わった(`AudioEvent::Changed`)。上の段の文を直し、開いていれば行を更新する。
    /// 閉じているときは開かない(SPEC §1: 結果の到着でペインを開かない)。
    pub fn audio_changed(&mut self, port: &mut dyn AudioPort) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.sync_solo_state(port);
        self.unsolo_if_endpoint_changed(port);
        let status = self.compose_status(port);
        if status != self.status {
            self.status = status;
            self.clamp_scroll();
            if self.is_visible() {
                effects.push(Effect::Redraw);
            }
        }
        // 取得前の空の一覧は、確定した「対象なし」と区別する(準備ができるまで行を作り直さない)。
        if self.is_open() && port.ready() {
            self.take_audio(port);
            if let Some(after) = self.regroup_after
                && port.frame_request() > after
            {
                // 開いた後に始まった取得の値が届いた: 1回だけ組を見直す(開いている間は、そのあと動かさない)。
                self.regroup_after = None;
                let (loud, silent, _) = self.partition(port.apps());
                let groups = (
                    loud.iter().map(|a| a.key.clone()).collect(),
                    silent.iter().map(|a| a.key.clone()).collect(),
                );
                if groups != self.built_groups {
                    let selected = self.rows.get(self.sel).map(|r| r.key.clone());
                    self.rebuild(port.apps());
                    if let Some(i) =
                        selected.and_then(|k| self.rows.iter().position(|r| r.key == k))
                        && !self.is_hidden(i)
                    {
                        self.sel = i;
                    }
                    self.ensure_visible();
                }
            }
            effects.extend(self.apply_apps(port.apps()));
        }
        effects
    }

    /// 命令の結果。同じ行・同じ種類の最新の要求の結果だけで表示を変える(Python 版の `_audio_result`)。
    /// - 期限を過ぎた(`Pending`): 取り消しではない。知らせを出して、遅れて届く結果を待ち続ける。
    /// - 成功: その種類の知らせを消し、本当の値で表示し直す。
    /// - 失敗: 200ms を待たずに、その場で知らせる。
    pub fn command_result(
        &mut self,
        id: u64,
        status: CommandStatus,
        error: &str,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Vec<Effect> {
        if let Some(effects) = self.tab_solo_audio_result(id, status, error, port, now) {
            return effects; // タブの例外のブラウザの解除・黙らせ直し(段階2e)
        }
        // ソロ・解除は、最新でない要求の結果も数える(結果待ちの間に選ばれた出力先を、全部終わってから判断する)。
        let solo_op = if status == CommandStatus::Pending {
            None
        } else {
            self.solo_ops.remove(&id)
        };
        let mut effects = self.audio_result(id, status, error, port, now);
        let Some(op) = solo_op else {
            return effects;
        };
        // ソロの状態が変わったかもしれない(閉じていても写しは直す: ソロはペインを閉じても続く)。
        self.sync_solo_state(port);
        self.apply_solo_look();
        if !self.solo_pending()
            && let Some(device) = self.device_waiting.take()
        {
            if op == OpKind::Unsolo && status != CommandStatus::Done {
                // 解けなかったときは切り替えない(切り替えた後では、元の機器のミュートを戻せなくなる)
            } else {
                effects.extend(self.choose_device_key(device, port, now));
            }
        }
        effects.push(Effect::Redraw);
        effects
    }

    /// 同じ行・同じ種類の最新の要求の結果で、表示を変える(`command_result` の本体)。
    fn audio_result(
        &mut self,
        id: u64,
        status: CommandStatus,
        error: &str,
        port: &mut dyn AudioPort,
        now: Instant,
    ) -> Vec<Effect> {
        let Some((kind, key)) = self
            .waiting
            .iter()
            .find(|(_, w)| w.id == id)
            .map(|(k, _)| k.clone())
        else {
            return Vec::new(); // 古い要求の結果(新しい要求がある)
        };
        let owner = (kind, id);
        match status {
            CommandStatus::Pending => {
                if let Some(w) = self.waiting.get_mut(&(kind, key.clone())) {
                    w.note_at = None;
                }
                let text = if error.is_empty() {
                    WAITING_NOTE
                } else {
                    error
                };
                self.set_note(&key, text, owner, now);
                self.clamp_scroll();
                return vec![Effect::Redraw];
            }
            CommandStatus::Superseded => {
                // 後から来た要求にまとめられた。最新はそちらなので、ここには来ないはず。
                self.waiting.remove(&(kind, key));
                return Vec::new();
            }
            CommandStatus::Done => {
                self.waiting.remove(&(kind, key.clone()));
                if let Some(row) = self.rows.iter_mut().find(|r| r.key == key)
                    && row.note.as_ref().is_some_and(|n| n.owner.0 == kind)
                {
                    row.note = None;
                }
            }
            CommandStatus::Failed => {
                self.waiting.remove(&(kind, key.clone()));
                let text = if error.is_empty() { ERR_UNKNOWN } else { error };
                let text = if kind == OpKind::Device {
                    format!("{text}{DEVICE_FAIL_HINT}")
                } else {
                    text.to_owned()
                };
                self.set_note(&key, &text, owner, now);
            }
        }
        self.clamp_scroll();
        self.take_audio(port);
        let mut effects = self.apply_apps(port.apps());
        if kind == OpKind::Device && status == CommandStatus::Done {
            // 切り替えたら一覧を畳む。選んでいた行は隠れたので、全体の行へ(Python 版と同じ)。
            self.devices_open = false;
            if let Some(m) = self.rows.iter_mut().find(|r| r.is_master()) {
                m.devices_open = false;
            }
            if self.is_hidden(self.sel) {
                self.move_selection(-1);
            }
            self.clamp_scroll();
        }
        effects.push(Effect::Redraw);
        effects
    }

    /// 一覧のスクロール(ホイール)。
    pub fn scroll_by(&mut self, delta: i32) -> Vec<Effect> {
        self.scroll = (self.scroll + delta).clamp(0, self.max_scroll());
        vec![Effect::Redraw]
    }

    /// 行の上端(一覧の中、論理ピクセル)。知らせのある行は高い。
    /// 畳んだタブの行など、いま見えていない行は数えない。
    pub fn row_top(&self, index: usize) -> i32 {
        (0..index.min(self.rows.len()))
            .filter(|i| !self.is_hidden(*i))
            .map(|i| row_height(&self.rows[i]) + ROW_GAP)
            .sum()
    }

    fn content_h(&self) -> i32 {
        if (0..self.rows.len()).all(|i| self.is_hidden(i)) {
            0
        } else {
            self.row_top(self.rows.len()) - ROW_GAP
        }
    }

    /// 一覧の見えている高さ(上の段の文を出しているときは、そのぶん低い)。
    pub fn viewport(&self) -> i32 {
        (self.viewport_h - status_height(&self.status)).max(0)
    }

    fn max_scroll(&self) -> i32 {
        (self.content_h() - self.viewport()).max(0)
    }

    fn clamp_scroll(&mut self) {
        self.scroll = self.scroll.clamp(0, self.max_scroll());
    }

    /// 選んでいる行が見えるようにスクロールする。
    pub fn ensure_visible(&mut self) {
        let Some(row) = self.rows.get(self.sel) else {
            return;
        };
        let top = self.row_top(self.sel);
        let bottom = top + row_height(row);
        if top < self.scroll {
            self.scroll = top;
        } else if bottom > self.scroll + self.viewport() {
            self.scroll = bottom - self.viewport();
        }
        self.clamp_scroll();
    }

    /// 窓の大きさが変わった(論理ピクセルでの一覧の高さ)。
    pub fn set_viewport(&mut self, h: i32) {
        self.viewport_h = h.max(0);
        self.clamp_scroll();
    }
}

/// 0〜1 の音量を、画面の 0〜100 にする。
pub(crate) fn percent_f64(volume: f64) -> i32 {
    (volume * 100.0).round().clamp(0.0, 100.0) as i32
}

fn progress(now: Instant, since: Instant, total: Duration) -> f32 {
    let t = now.saturating_duration_since(since).as_secs_f32() / total.as_secs_f32();
    t.clamp(0.0, 1.0)
}

pub mod media;
pub mod playback;
pub mod tab_solo;
pub mod tabs;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_support;
