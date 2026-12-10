# 学習ノート 段階1c-2: ペインのタブの行

題材: `src/pane/tabs.rs`(タブの行の状態と命令)、`src/pane.rs`(行の種類による振り分け)、`src/pane_view.rs`(字下げ・印・「?」・接続の表示)、`src/win/pane_window.rs`(拡張への命令の送り出し)、`src/win/foreground.rs`(前面に出す許可)、`src/pane/tabs/tests.rs`(Python の `test_1c_pane`)。
Python 版の `pane.py` の `TabRow`・`set_tabs`・`_sync_tab_rows`・`_on_activate`・`_flush_tab_volumes`・`toggle_collapsed` と、`app.py` の `_grant_tab_foreground` にあたる。

## 1. 行は1種類のまま、「タブの印」を足した

Python 版は `AppRow` を継いだ `TabRow` という別のクラスだった(ウィジェットの継承)。Rust 版は行の型(`PaneRow`)を分けずに、タブのときだけ中身が入る欄を1つ足した:

```rust
pub struct PaneRow {
    pub key: String,
    ...
    pub tab: Option<tabs::TabRow>,   // タブの行なら Some(最新の状態など)、アプリの行は None
}
```

`Option` は「あるかもしれないし、無いかもしれない」。行の種類で違うのは「音量を動かせるか」「印」「メーター」くらいなので、それぞれを小さな関数にした:

```rust
pub fn volume_usable(&self) -> bool {
    !self.gone && self.tab.as_ref().is_none_or(|t| t.info.target.is_some() && !t.info.discarded)
}
```

`is_none_or` は「None なら true、Some なら中身で判定」。アプリの行(None)は消えていなければ動かせる。タブの行は、操作できる動画があって休止中でないときだけ。

印も1か所で決める(`badge()`): アプリが消えた「終了」、タブが消えた「状態未取得」、「休止中」「凍結中」「保護」。描く側(`pane_view`)は、この結果を描くだけ。

## 2. 命令は「積む」だけ。送るのは窓の側

ペイン(`Pane`)は拡張との通信(`BridgeService`)を知らない。タブへの命令は列に積む:

```rust
pub struct TabCommand { pub key: String, pub tab: TabInfo, pub op: TabOp }   // TabOp: Volume / Mute / Activate
```

窓の側が、ペインへの入力のあと必ず通る `run_effects` で取り出して送り、返ってきた番号をペインへ返す:

```rust
for c in u.pane.take_tab_commands() {
    let id = match &c.op {
        TabOp::Volume(v) => bridge.set_tab_volume(&c.tab, *v),
        TabOp::Mute(m) => Some(bridge.set_tab_mute(&c.tab, *m)),
        TabOp::Activate => { grant_foreground(...); Some(bridge.activate_tab(&c.tab)) }
    };
    if let Some(id) = id { u.pane.track_tab_command(id, &c.key, c.op.name()); }
}
```

1a-3 の `Effect`(窓にやってほしいことを返す)と同じ考え。おかげでテストは、積まれた命令を見るだけで「何を送ったか」が分かる(Python 版の FakeTabs の代わり)。

## 3. 押しっぱなしの音量: 60ms ごとに最後の値だけ

タブの音量は、→ を押すたびにバーはすぐ動かし、命令は 60ms ごとに最後の値だけ送る。

```rust
self.tabs.volumes.insert(key, value as f64 / 100.0);   // 同じタブの前の値は上書き
if self.tabs.send_at.is_none() { self.tabs.send_at = Some(now + TAB_SEND); }
```

`tick` で締め切りを過ぎたら、溜めた分を命令にする。Python 版は `QTimer` を仕掛けていた。Rust 版は 1a-4 の「200ms」と同じく、時計でなく締め切りの時刻で持つ。

あわせて、動かした直後 0.8 秒は、拡張から来た音量でバーを上書きしない(`hold_until`)。命令 → 動画の音量が変わる → 拡張が知らせ返す、の間に古い値が届いて、押しっぱなしの最中にバーが巻き戻っていた(Python 版 11/18 の不具合)。

スライダーを掴んだときは、そのときの動画(`grabbed`)を覚えて、掴んでいる間はそこへ送り続ける(途中でページの動画が入れ替わっても、別の動画を動かさない。SPEC §5)。

## 4. 子のモジュールは親の「private」を使える

タブまわりは `src/pane/tabs.rs` に分けた。`pane.rs` に `pub mod tabs;` と書くと、`pane` の子のモジュールになる。

```rust
// src/pane/tabs.rs
impl Pane {
    pub(super) fn sync_tab_rows(&mut self, now: Instant) { ... self.clamp_scroll(); ... }
}
```

- `impl Pane` は、同じ crate の中ならどのファイルにでも書ける(Python のクラスは1か所にまとめて書く)。
- Rust の private は「そのモジュールと、その子孫から見える」。だから `tabs.rs` から `Pane` の private な欄(`self.rows`・`self.loud_end`)や関数(`clamp_scroll`・`set_note`)を使える。
- `pub(super)` は「親のモジュール(`pane`)までに見せる」。外(窓の側)には見せない。

## 5. 畳んだ行は、数えない

Tab でタブの行を畳むと、行は消さずに「見えていない」扱いにする(`is_hidden`)。

- ↑↓ は見えている行だけをたどる(`move_selection`)。
- 畳んだときにタブの行を選んでいたら、上(親のブラウザの行)へ移す。
- レイアウト・スクロールの計算(`row_top`)は見えている行だけで足す。

Python 版はウィジェットを `hide()` すれば Qt がレイアウトから外してくれた。Rust 版は自分で描いているので、「見えていない行は場所を取らない」を自分で書く(`collapsed_tab_rows_take_no_space` で確かめた)。

## 6. 仮の親の行

ブラウザがまだ音を出していない(音声セッションが無い)のに、タブの知らせが来ることがある。そのときは、タブの情報だけで仮の親の行(`browser:helium`)を作る。音量は操作できない(`gone`)が、印は出さない。あとで本物の Helium の音声セッションが現れたら、その場所を引き継ぐ(`replace_browser_parent`)。

## 7. タブへ移動と、前面に出す許可

Enter・題名でタブへ移動する。

- 返事を待っている間は、ペインを勝手に閉じない。ブラウザが前に出てペインのフォーカスが外れても、閉じずに結果を待つ。成功したら閉じる(📍固定中は閉じない)。失敗なら理由を行に出す。
- Python 版のテストの FakeTabs はその場で閉じていた(同期の窓口)。Rust 版のテストは本番と同じく、返事を返してから閉じることを確かめる。
- 送る直前に、ブラウザへ前面に出る許可を渡す(`AllowSetForegroundWindow`)。その exe のタスクバーに出る窓が、1つのプロセスに定まるときだけ(`src/win/foreground.rs`)。

`EnumWindows` は窓ごとに自分の関数を呼んでくれる。集める先(`Vec<u32>`)の場所を数(`LPARAM`)にして渡し、関数の中で元の形に戻す:

```rust
EnumWindows(Some(collect), LPARAM(&mut pids as *mut Vec<u32> as isize));
// collect の中
let pids = &mut *(lparam.0 as *mut Vec<u32>);
```

1b のフックは `thread_local!` に置いたが、`EnumWindows` は呼んだ関数の中で全部済む(呼び終わるまで pids が生きている)ので、場所を直接渡せる。

## 8. まだのこと

- **ファビコン**: タブの行の頭は、いまは共通の記号(地球、Segoe Fluent Icons の `E774`)。拡張は data URL の画像(PNG など)を送ってくるが、GDI で描くには画像を読む仕組み(Windows の WIC)が要る。1c-3 以降で。
- **アプリの行の Enter(アプリの窓を前に出す)**: 計画のどの段階にも入っていなかった。`test_pin` の `pinned_stays_after_tab_activate_and_front` の後半(アプリの分)は、そのときに移す。

## 9. 確かめたこと

- `cargo test`: 211件(1c-1 から 34件増えた)。
  - Python の `test_1c_pane` 25件(`tabs_pane_` 23・`synthetic_browser_` 2)と、`test_pin` の `pinned_stays_after_tab_activate_and_front`(タブの分)。
  - `test_no_stray_top_level_windows` は、Qt の部品が単独の窓として一瞬出る不具合の確かめ。Rust 版の行は窓ではないので、その不具合は起きない。残りの確かめ(畳んだまま足した行は隠れている)を移した。
  - 新しく書いた決まり: 返事を待つ間はフォーカスが外れても閉じない・二重に移動しない、失敗の知らせと成功で消える、仮の親を本物が引き継ぐ、掴んだ動画へ送り続ける、など8件。
- 変異の確認(12/06、Claude): 25通りに壊して、はじめ19通りを捕まえた。素通りした6通りは、テストを足して捕まえた:
  - 60ms ごとにまとめる決まり(2通り): Python 版のテストはキーを一気に押していて、まとめなくても送る回数が変わらなかった。20ms おきに押すテストを足した。
  - 送る直前に休止したタブへ送らない・版が違うときの表示・タブの行のメーター・畳んだ行が場所を取らない: それぞれテストを足した。
- 画面に出さずに描いた画像(`examples/render_pane.rs` の5枚目): Helium の下に字下げしたタブ、ミュート・休止中(灰色のつまみ)・保護・状態未取得(「?」と灰色)、タイトルの右の「拡張: 接続中」を見た。

## 10. 段階1c-3: いまの拡張とつないだ手確認(12/06 PC-A 16:24〜16:32、ユーザー確認とログ)

Python 版の常駐を止めて、`target\debug\otosata.exe` を引数なしで起動した(ログ `start ... bridge=true demo=false`)。拡張(0.6.0)は何も変えていない。

| # | 操作 | 結果 |
|---|---|---|
| 0・1 | 起動して30秒ほど待ち、`Ctrl+Shift+1` | OK: 「拡張: 接続中」。ログでは起動から25秒で `bridge: connected` → `hello proto=5 ext=0.6.0`(止まった常駐へのつなぎ直しを、拡張が間を空けて試している) |
| 2 | Helium の行の下 | OK: 字下げしたタブAの行 |
| 3 | タブAの行で ←→ | OK: 5 ずつ変わり、動画の音と YouTube のつまみも変わる。Helium の行は変わらない |
| 4 | タブAの行で `M` を2回 | OK: 音が消えてタブの見出しにミュートの印、2回目で戻る |
| 5 | タブBを前にして、タブAの行で `Enter` | OK: Helium が前に出てタブAが選ばれ、ペインが閉じる。ログ `tab foreground grant mode=Key ok=true reason=unique pid` → `ext: activate request=20` |
| 6 | 📍固定して、タブAの題名を押す | OK: タブAへ移り、ペインは残る |
| 7 | Helium の行で `Tab` を2回 | OK: タブの行が隠れて、戻る |
| 8 | 固定したままタブAを閉じる | OK: 灰色・「状態未取得」・「?」。開き直すと行は無い(ログ `ext: tab ... removed`) |
| 9 | 拡張を再読み込み | OK: つなぎ直してタブの行が戻り、←→ も効く。ログでは切れてから 0.1 秒で `connected` → `hello proto=5` |
| 10 | Helium を全部閉じて起動し直す | OK: 「接続中」でタブの行が出て操作できる。ログでは切れてから 11 秒でつなぎ直し |
| 11 | `--quit` | OK: 表示は 0。ログ `quit` → `audio shutdown finished` → `exit code=0` |

タブへの命令の失敗(`bridge: command ... failed`)と警告は1件も出なかった。1c の合格の条件「いまの拡張をそのままつないで動く」を満たした。

拡張のログ(`ext: frozen-check ...`・`{"frozen":...}`)が 5〜30 秒ごとに数行ずつ出る。Python 版も同じものを書いている(拡張の側の診断)。

## 11. おまけ: 音量バーの色をトレイから変える(12/06 ユーザーの頼み)

Python 版と同じく、トレイの右クリックに「音量バーの色を変える…」「音量バーの色を既定に戻す」を足した。選んだ色は `data\settings.json` の `bar_color` に `#rrggbb` で書く(Rust 版の設定。Python 版の設定とは別)。メーターの点いた棒も同じ色になる。

- 色を選ぶ画面は Windows の標準(`ChooseColorW`)。閉じるまで戻らないが、その間も画面の中のメッセージループが合図とタイマーを回す(ペインの滑り・音声の結果は止まらない)。だから、何も借りていないところで呼ぶ(学習ノート03の再入と同じ注意)。
- Win32 の色は `0x00BBGGRR`(青が上の桁)、設定と描く側は `0xRRGGBB`。`colorref` と `rgb_from_colorref` で行き来する(`bar_color_hex_round_trips` で、選んだ色 → 設定 → 描く色が同じになることを確かめた)。
- 既定の色のときは「既定に戻す」を灰色にして押せなくした。
- あわせて、起動時に「自動で捨てない守り」の設定を拡張へ送るようにした(Python 版と同じ。1c の取りこぼし。拡張の既定と同じ値なので、手確認の結果は変わらない)。

