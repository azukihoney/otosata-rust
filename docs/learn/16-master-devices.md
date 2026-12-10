# 学習ノート 段階2a: 全体の音量の行と出力先の一覧

題材: `src/audio_worker.rs`(`Op::Device`・全体の音量の書き込み・`poll_after_now`)、`src/core_audio.rs` と `src/core_audio/policy.rs`(本物の書き込み・IPolicyConfig)、`src/audio_demo.rs`(架空の出力機器)、`src/pane.rs`(全体の行・一覧の行・開いた後の見直し)、`src/pane_view.rs`(一覧の行の描き方と押した場所)、`src/win/pane_window.rs`(サウンド設定を開く)、テストは `src/pane/tests/master.rs` と `src/audio_worker/tests.rs` の後半。
Python 版の `pane.py` の `MasterRow`・`DeviceRow`・`toggle_devices`・`_on_device`・`_audio_changed_rows` と、`audio.py` の `set_master_for`・`set_default_device`、`audio_worker.py` の `poll_after_now` にあたる。

## 1. 段階2 を6つに分けた(12/06)

段階2 は Python 版で11月に一番詰めたところ(ソロと戻し)。1a・1c・1e と同じく、土台から順に分けた。

| | 中身 | 手確認 |
|---|---|---|
| **2a** | 全体の音量の行と出力先の一覧(ソロ抜き)、開いた後に1回だけ組を見直す(このノート) | 2b でまとめて |
| 2b | アプリのソロ(所有記録・戻す・薄く見せる・切り替える前に解く) | ○ |
| 2c | 再起動したアプリへの引継ぎ | — |
| 2d | ソロ中に出力先が替わった・戻った | ○ |
| 2e | ソロ中のタブの M(タブ単位の例外) | — |
| 2f | 終了時の戻しと警告 | ○(段階2 全体) |

## 2. 見た目

```
🔊 ヘッドホン (デモ)          [▾ 出力先] ▂▄▆█   ← 全体の音量の行(名前か印を押すと一覧を開閉)
🔊 ━━━━━━━━━━━━━━━━━●          60
     ● ヘッドホン (デモ)                         ← いまの出力先に ●
       スピーカー (デモ)                          ← Enter・クリックで切り替える
       Windows のサウンド設定を開く               ← 非公開の切り替えが壊れたときの逃げ道
☰ Helium
…
```

- 開いたときは一覧を畳んでおき、最初に選ぶのは一番上のアプリ(全体の行は ↑ で選べる)。
- ←→・M・ホイールは全体の音量に効く。アプリの音量には効かない。
- 切り替えに成功したら一覧を畳み、全体の行を選ぶ。失敗したら全体の行に「…。「Windows のサウンド設定を開く」からも切り替えられます」を出して、一覧は開いたまま。
- 出力機器が抜かれたら、全体の行は灰色(`gone`)。開いたときに出力機器が無ければ、全体の行も一覧も出さない。開いている間に現れたら、一番上に足す。

`examples/render_pane.rs` の 6 枚目(`pane-light-master.bmp`・`pane-dark-master.bmp`)がこの形。

## 3. 全体の行も一覧の行も「行」の1つ

1e-1 で「組の見出し」を `PaneRow` の印(`is_group`)で表したのと同じやり方にした。

```rust
pub struct PaneRow {
    ...
    /// 出力先の一覧の行なら、それがいまの出力先か。ほかの行は None。
    pub device: Option<bool>,
    /// 全体の音量の行で、出力先の一覧を開いているか(印の ▸/▾)。
    pub devices_open: bool,
}

pub fn is_master(&self) -> bool { self.key == MASTER_KEY }
pub fn is_device(&self) -> bool { self.device.is_some() }
```

`Option<bool>` は「3つの状態」: `None`(一覧の行ではない)・`Some(true)`(いまの出力先)・`Some(false)`(ほかの機器)。Python 版はクラスを分けて(`DeviceRow`)、`isinstance` で見分けていた。Rust でも `enum RowKind { App, Tab(..), Group, Master, Device(bool) }` に分ける手はあるが、いまの行は「どの種類でも同じ所(高さ・選択・スクロール・隠す)」を通るので、印を足すほうが変更が少なかった。

隠す判定に1行足しただけで、↑↓・レイアウト・スクロールが一覧を飛ばすようになったのは 1e-1 と同じ:

```rust
(r.is_tab() && self.collapsed())
    || (r.silent && !self.group_open)
    || (r.is_device() && !self.devices_open)
```

## 4. 命令に「値を持つ種類」を足す: `Op::Device(String)`

```rust
pub enum Op {
    Poll(PollKind),
    Volume(f32),
    Mute(bool),
    Device(String),   // 2a で足した。切り替え先の機器 ID を持つ
    Shutdown,
}
```

Python 版は `Request(op="device", value="dev-b")` のように、種類(文字列)と値(何でも入る)を別々に持っていた。Rust の enum は「種類ごとに持つ値の型」を決められるので、`Op::Device` には必ず ID が付き、`Op::Shutdown` には何も付かない。値を取り出すときは `if let`:

```rust
if let Op::Device(id) = &req.op {           // & で借りる(req から ID を取り上げない)
    return self.backend.set_default_device(id).map_err(ExecError::Unknown);
}
```

`String` を持つようになったので、`Op` は `Copy`(勝手に写される)にはできない(`f32`・`bool` だけなら `Copy` にできた)。前から `Clone` だけだったので、困るところは無かった。

全体の音量は新しい種類を作らず、行の key が `MASTER_KEY` の `Volume`・`Mute` にした(Python 版と同じ)。ワーカーの確かめ(書く直前に、要求を作ったときのセッションと同じか)は、全体の音量と切り替えでは「出力先が同じか」だけを見る。

## 5. トレイトの「既定の中身」で、古い偽物を書き直さずに済ませる

ペインが使う音声の窓口(`AudioPort`)に、全体の音量・機器の一覧・「今より後の取得」を足した。

```rust
pub trait AudioPort {
    fn apps(&self) -> &[AppInfo];
    ...
    fn master(&self) -> Option<&Master> { None }           // 既定: 出力機器なし
    fn devices(&self) -> &[Device] { &[] }
    fn poll_state_after_now(&mut self) -> Option<u64> {
        self.poll_state();                                 // 既定: ふつうに頼む
        None                                               // 境は分からない(見直さない)
    }
}
```

中身を書いておいた関数は、実装する側(`impl AudioPort for …`)で書かなくてもよい。1a〜1e のテストの偽物(`FakePort`・`DemoPort`・`render_pane` の `Port`)は何も直さずに、そのままコンパイルが通った。「出力機器なし」の窓口として振る舞うので、それらのテストの並びの期待値にも全体の行は入らない。

Python 版は「持っていなければ `getattr(b, "solo_endpoint", "")`」のように、使う側で有無を確かめていた。Rust は窓口の側で「無いときの答え」を決めておく。

## 6. 非公開の COM の窓口を、ファイルを分けて持つ

段階0.5 の試作⑥-b(`examples/probe_device_switch.rs`)の IPolicyConfig を、`src/core_audio/policy.rs` へ移した。

```rust
// src/core_audio.rs
mod policy;            // → src/core_audio/policy.rs を読む
```

```rust
// src/core_audio/policy.rs の先頭
#![allow(non_snake_case)]   // ! 付き = このファイル全体に効く(Windows の関数名 GetMixFormat のまま書くため)
```

- `#[windows_core::interface("f8679f50-…")]` が、`unsafe trait IPolicyConfig` から COM の呼び出し(関数の表の何番目を呼ぶか)を作る。使うのは12番目の `SetDefaultEndpoint` だけでも、前の11個を順番どおりに並べる必要がある。
- 外から見えるのは `pub fn set_default_endpoint(id)` だけ。窓口は呼ぶたびに作って、その場で捨てる(持ち主の決まりが単純になる)。
- 3つの役割(既定・マルチメディア・通信)をまとめて切り替える。壊れていたら `Ok(false)` を返して、常駐は落とさない。

## 7. COM に触る判断を、COM なしで確かめる

Python 版のテストは、`object.__new__(CoreAudioBackend)` で中身の無い backend を作り、偽の COM の口(`Volume` クラス)を差し込んでいた。Rust の COM の参照は偽物を作りにくいので、判断だけを小さな関数に出した:

```rust
/// 全体の音量を書いてよいか: 手元の口が要求の出力先のもので、今の既定もその出力先のときだけ。
fn master_write_allowed(cached: Option<&str>, endpoint: &str, default_now: &str) -> bool {
    cached == Some(endpoint) && default_now == endpoint
}

/// 終わったプロセスのセッションなら true(並べない)。番号の覚えも捨てる。
fn skip_exited<V>(cache: &mut HashMap<u32, V>, pid: u32, is_system: bool,
                  alive: impl FnOnce(u32) -> bool) -> bool { … }
```

- `cached == Some(endpoint)`: `Option<&str>` と `Some(&str)` を `==` で比べられる。「無い」か「違う」なら false。
- `skip_exited<V>` の `<V>` は「覚えの中身の型は何でもよい」。本番は `ProcInfo`、テストは `&str` を入れる。
- `alive: impl FnOnce(u32) -> bool` は「pid を受けて bool を返す関数なら何でも」。本番は `process_alive`(Win32 で調べる)を渡し、テストは `|pid| pid == 10` のような閉包を渡す。Python の `mock.patch("psutil.pid_exists", …)` の代わり。システム音と pid 0 では呼ばないことは、呼ばれたら落ちる閉包(`|_| panic!()`)で確かめた。

## 8. 開いた後の最初の取得で、1回だけ組を見直す(R3)

閉じている間は取り直していないので、開いた瞬間の並びは古いことがある(11/21 PC-A: 再生を始めた mpv が「音声プロセス(無音/停止)」に入っていた)。

```rust
// 開くとき
self.regroup_after = port.poll_state_after_now();   // 境の番号
// 値が届いたとき
if let Some(after) = self.regroup_after
    && port.frame_request() > after                 // 境より後の要求で取った値
{
    self.regroup_after = None;                      // 1回だけ
    if 組が違う { 作り直す(選んでいた行はそのまま) }
}
```

`if let … && 条件` は Rust 2024 の書き方(let の連鎖)。前は `if let` の中にもう1つ `if` を入れ子にしていた。

**「今より後」が要る理由(11/21 査読 R3)**: 開いた瞬間に、開く前に始まった取得が走っていることがある。その取得は「開く前の値」を返すのに、届くのは開いた後。届いた順で見ると、古い値で見直しを使い切ってしまう。だから要求の番号で新旧を見る。さらに、同じ種類の取得が走っているときは重ねて頼まない決まり(1a-2)なので、`poll_after_now` は「走っている取得が終わったら、もう1回取る」(`repoll`)を覚える。

### 変異の確認で見つかった、緩いテスト

このテスト(`regroup_result_captured_before_open_does_not_use_up_the_regroup`)は、最初の版では `repoll` を消しても通ってしまった。調べると、待つ間にペインの時計も進めていたので、1秒ごとの取り直し(開いてから1秒後に来る)が代わりに見直していた。待つ間はペインの時計を止める形に直したら、`repoll` を消すと落ちるようになった。テストが「直しのおかげで通っている」のか「別の道で通っている」のかは、直しを壊してみないと分からない(AGENTS.md の変異の確認の決まりの理由)。

あわせて、偽の backend に「値を読み終えてから待つ門」(`capture_late_gate`)を足した。前からある門(`capture_gate`)は読む前に待つので、「取り終えた値があとで届く」形が作れなかった。

## 9. 行を差し込むときの帳尻: `splice` と `loud_end`

全体の行と一覧は一番上にあるので、あとから足したり作り直したりすると、下の行の位置が全部ずれる。ペインは「鳴っている組の終わり」(`loud_end`、新しいアプリを足す位置)と「選んでいる行」(`sel`)を位置で持っているので、一緒にずらす:

```rust
fn insert_rows(&mut self, at: usize, new: Vec<PaneRow>) {
    let n = new.len();
    if at <= self.loud_end { self.loud_end += n; }
    if at <= self.sel && !self.rows.is_empty() { self.sel += n; }
    self.rows.splice(at..at, new);     // at の位置に new を差し込む(何も消さない)
}
```

`Vec::splice(範囲, 入れるもの)` は「範囲を消して、そこへ入れる」。範囲を `at..at`(空)にすると、差し込むだけになる。Python 版は行を dict と `order`(key の並び)で持ち、組の見出しやシステム音の行を探してその前に入れていたので、この帳尻は要らなかった。Rust 版は位置で持つ代わりに、ずらし忘れをテスト(`master_appears_while_open_goes_on_top_and_keeps_selection` など)で捕まえる。

## 10. 移したテストと、変異の確認

| Python | Rust |
|---|---|
| `test_2_master_solo` の MasterTest(11) | `src/pane/tests/master.rs` の `master_*`(11) |
| `ServiceTest` の `device_switch_refreshes_master_and_device_flags`・`device_read_failure_does_not_replace_devices_with_empty` | `service_*`(2) |
| `PaneAsyncTest` の `gui_open_volume_mute_solo_and_device_results` の出力先の分 | 同じテストに足した |
| `test_open_regroup` の RegroupTest(4)・DeviceListOnOpenTest(3)・GoneRowTest(2) | `regroup_*`・`device_list_on_open_*`・`gone_row_*` |
| GoneRowTest の `disabled_slider_is_not_drawn_like_empty`(Qt のスタイルシート) | 1a-3 の `gone_row_draws_badge_and_grey_bar`(消えた行のつまみは灰色で、埋まっていない側は塗らない) |
| DeadProcessTest(3) | `core_audio` の `dead_process_*`(3) |
| `CoreIdentityTest.test_master_command_never_rebinds_to_new_default` | `core_identity_master_command_never_rebinds_to_new_default` |

Python に無い確かめ(2a で書いた判断): 全体の音量はセッションを通らず出力先へ書く・`poll_after_now` が走っている取得の後にもう1回だけ取る・開いている間に出力機器が現れる・一覧が変わっても選んでいる行と組の終わりがずれない・一覧の行では音量もミュートも頼まない・失敗の案内は切り替えのときだけ・アプリが1つも無くても開いた一覧を畳まない・結果待ちの全体の音量を古い値で戻さない・デモの出力先の切り替え。

テストは計347件(312 → 347)。変異25件をすべて検出(2件はテストを直す・足してから: 上の R3 のテストと、結果待ちの全体の音量)。

## 11. 手確認

2a だけの手確認はしない(計画: 2b の終わりにまとめる)。本物の出力先の切り替え(IPolicyConfig)は段階0.5 の試作⑥-b で確かめ済みで、2b の手確認で常駐から押して確かめる。`--demo` なら、本物の出力先に触らずに一覧の開閉と切り替えを試せる。
