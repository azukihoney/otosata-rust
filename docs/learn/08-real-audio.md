# 学習ノート 段階1a-4: 本物の音声につなぐ

題材: `src/pane.rs`(結果を待つ間の扱い)、`src/pane_view.rs`・`src/gdi_paint.rs`(知らせを描く)、`src/win/pane_window.rs`(名前のツールチップ)、`src/win/resident.rs`(トレイのアイコン)、`examples/make_icon.rs`・`assets/`・`build.rs`(exe のアイコンとマニフェスト)、`src/audio_worker/tests.rs` の `pane_async_*`(Python の `PaneAsyncTest`)。
Python 版の `pane.py` の `_request_audio`・`_audio_result`・`_update_audio_note` にあたる。

## 1. 1a-3 との違い: 結果は「あとから」来る

`--demo` の偽の音声は、頼んだらすぐ返事をする。本物の Core Audio は、ふつうは数十 ms、混んでいると 2 秒を超えることもある(SPEC §1)。ペインは返事を待たずに動き続け、返事が来たら表示を直す。

返事の種類は4つ(`CommandStatus`):

| 状態 | 意味 | ペインがすること |
|---|---|---|
| `Done` | できた | その種類の知らせを消して、本当の値で描き直す |
| `Failed` | できなかった | 200ms を待たずに、すぐ行に知らせる |
| `Pending` | 2 秒たっても返事が無い | 「応答が遅れています」を出す。**取り消しではない**ので、待ち続ける |
| `Superseded` | 後から来た同じ行の音量にまとめられた | 何もしない(最新はそちら) |

## 2. 「最新の要求」だけを見る

同じ行で M を続けて押すと、要求が2つ飛ぶ。1つ目の返事で表示を変えると、2つ目の結果を待っている間に表示がばたつく。そこで、行と種類ごとに **最新の要求だけ** を覚える:

```rust
waiting: HashMap<(OpKind, String), Waiting>,   // (音量かミュートか, 行) → 最新の要求

struct Waiting {
    id: u64,                    // 要求 ID
    mute: bool,                 // ミュートなら、頼んだ値
    note_at: Option<Instant>,   // この時刻にまだ待っていたら「変更を確認中です」
}
```

1a-3 では `pending_volume` と `pending_mute` の2つの表だった。キーに種類を入れて1つにまとめたので、「同じ行・同じ種類」の判定が `HashMap` の検索1回になる。

Python 版は `_audio_pending`(全部の要求)と `_audio_latest`(最新)の2つを持っていた。Rust 版は最新だけを持つ。古い要求の返事は、`waiting` の中に同じ ID が無いので、自然に無視される:

```rust
let Some((kind, key)) = self.waiting.iter().find(|(_, w)| w.id == id).map(|(k, _)| k.clone())
else {
    return Vec::new(); // 古い要求の結果(新しい要求がある)
};
```

`let ... else` は「形が合わなければ、ここで抜ける」。Python の `if pending is None: return` と同じ役。

## 3. ミュートは結果が届くまで成功の表示にしない

1a-3 では、M を押したらすぐ記号を変えていた(楽観的な表示)。Python 版は、結果が届くまで変えない(`test_gui_open_volume_mute_solo_and_device_results` の「結果が来るまで成功表示にしない」)。1a-4 で Python 版に合わせた。

続けて押したときは、**待っている要求の逆** を頼む。表示はまだ変わっていないので、表示の逆を頼むと「ミュート → ミュート」になってしまう:

```rust
let current = self.waiting.get(&(OpKind::Mute, key.clone())).map_or(row.muted, |w| w.mute);
let target = !current;
```

`map_or(既定の値, 関数)` は「`Some` なら関数を通した値、`None` なら既定の値」。Python なら `w.mute if w is not None else row.muted`。

音量は逆で、入れた値をすぐ表示し、返事を待つ間も古い値で戻さない(つまみが指から逃げないように)。

## 4. 200ms は「時計」ではなく「締め切りの時刻」

Python 版は、要求のたびに `QTimer.singleShot(200, ...)` で時計を仕掛けていた。Rust 版は、締め切りの時刻を覚えておいて、`tick(now)` のときに過ぎたかを見る:

```rust
for ((kind, key), w) in self.waiting.iter_mut() {
    if w.note_at.is_some_and(|t| now >= t) {
        w.note_at = None;               // 1回だけ出す
        due.push((*kind, key.clone(), w.id));
    }
}
```

新しい要求で `waiting` の中身を入れ替えると、古い要求の締め切りも一緒に消える。だから「古い要求の 200ms で、新しい要求の知らせを出してしまう」ことが起きない(Python 版は、時計が鳴ったときに最新かどうかを確かめていた)。

`iter_mut()` で回しながら `self.set_note(...)` は呼べない(`self.waiting` を書き換え用に借りている最中に、`self` 全体をもう一度借りることになる)。そこで、いったん `due` に集めて、借用が終わってから知らせを出している。Rust の借用の決まりが、コードの順番を決める例。

テストでは時間を引数で渡せるので、`t.wait(150)` → 知らせなし、`t.wait(60)` → 知らせあり、と ms 単位で確かめられる(`waiting_note_only_after_delay_and_cleared_by_result`)。

## 5. 知らせのある行は背が高い

知らせは行の下に2行まで出す。行の高さが行ごとに変わるので、「n 行目の上端 = n × 54」の掛け算が使えなくなった。前の行の高さを足していく:

```rust
pub fn row_top(&self, index: usize) -> i32 {
    self.rows[..index.min(self.rows.len())]
        .iter()
        .map(|r| row_height(r) + ROW_GAP)
        .sum()
}
```

`.map(...).sum()` は Python の `sum(row_height(r) + ROW_GAP for r in rows[:index])`。スクロール・選んだ行を見せる計算・レイアウトは、全部この高さを使う(描画と判定がずれない)。

## 6. 上の段の文: 取得中・読めない・本当に無い

```rust
pub fn status_text(ready: bool, error: &str, has_output: bool) -> String {
    if !error.is_empty() { error }                    // 読めなかった(前の値は残す)
    else if !ready { "音声の状態を取得中です" }         // まだ1回も読めていない
    else if !has_output { "利用できる出力機器がありません" }  // 読めて、本当に無い
    else { "" }
}
```

3つを分けるのは、起動直後の空の一覧を「アプリが1つも無い」と見せないため(`test_cold_loading_failure_and_real_no_device_are_distinct`)。準備ができる前の `Changed` では、行を作り直さない。

`AudioPort` の trait に `ready()`・`error()`・`has_output()` を足した。ペインは `AudioService` の中身を知らずに、この3つだけを聞く。

## 7. 折り返す文を描く

`Draw::Para` を足した。GDI の `DrawTextW` に `DT_WORDBREAK`(折り返す)・`DT_EDITCONTROL`(途中で切れた行を描かない)・`DT_END_ELLIPSIS`(入りきらなければ「…」)を付ける。日本語は単語の区切りが無いので、どこででも折り返す。

## 8. ツールチップ(名前の全部を見る)

Win32 のツールチップは、それ自体が1つの窓。ペインの窓に「道具」を1つ登録して、カーソルが名前の上に来るたびに、道具の範囲と文を差し替える:

```rust
SendMessageW(tip, TTM_NEWTOOLRECTW, None, Some(LPARAM(&ti as *const _ as isize)));
SendMessageW(tip, TTM_UPDATETIPTEXTW, None, Some(LPARAM(&ti as *const _ as isize)));
```

`&ti as *const _ as isize` は「構造体の場所(ポインタ)を、数として渡す」。Win32 のメッセージは引数が2つの数(`WPARAM`・`LPARAM`)しかないので、構造体は場所を数にして渡す。受け取った側は、その場で中身を写し取る(だから `ti` はこの関数の中で生きていればよい)。

- `TTF_SUBCLASS`: ツールチップがペインの窓のマウスの知らせを横から見て、出す・隠すを自分でする。
- `TTS_ALWAYSTIP`: マウスで開いたペインは前面にならない。前面でなくても出す。
- 送るのは、借用を外してから(ツールチップはペインの窓へ知らせを送り返すことがある)。

## 9. exe のアイコンとマニフェスト

Python 版は Qt の標準の絵(スピーカー)をトレイに出していた。Rust 版は、exe そのものにアイコンを入れる。

1. `examples/make_icon.rs` が、Segoe Fluent Icons のスピーカー(`E767`。ミュートのボタンと同じ記号)を 16〜256 の 8 つの大きさで描いて、`assets/otosata.ico` にまとめる。白い字を黒地に描いて、明るさをそのまま「不透明さ」にする。1回作ってリポジトリに入れる(ビルドのたびには作らない)。
2. `assets/otosata.rc` に、アイコン(1番)とマニフェスト(1番、種類 24)を書く。
3. `build.rs` が `embed-resource` で Windows SDK の `RC.EXE` を呼び、exe に入れる。

`build.rs` は「ビルドの前に動く Rust のプログラム」。Python には無い仕組みで、近いのは setup.py の中で何かを作る処理。

マニフェストで「コモンコントロール 6」を使うと宣言した。これが無いと、ツールチップが古い見た目になり、`TTTOOLINFOW` の大きさも古い版と合わない。

トレイは `LoadImageW(exe, 1番, 小さいアイコンの大きさ)` で読む。`LR_SHARED` を付けたので、持ち主は Windows(こちらで捨てない)。

## 10. Python のテストをどう移したか(`PaneAsyncTest`)

Python 版は、本物の `AudioService`(偽の backend)とペインの窓を作り、`QTest.qWait` で本当に待っていた。Rust 版は、本物の `AudioService` と `Pane`(状態機械)をつなぐ `PaneHarness` を作った:

- ワーカーとの往復は本当の時間で待つ(`until`)。
- ペインの時計(`clock`)はテストが進める。「100ms 後に2回目を押す → 220ms では出ない → 340ms で出る」を、本当に 340ms 待たずに確かめられる。本当の時間は数 ms しか経たないので、2 秒の期限超過が途中で混ざらない。

| Python のテスト | Rust のテスト |
|---|---|
| `test_gui_open_volume_mute_solo_and_device_results`(開く・音量・ミュート) | `pane_async_gui_open_volume_mute_solo_and_device_results`(ソロと出力先は段階2) |
| `test_fast_audio_result_never_flashes_waiting_note` | `pane_async_fast_audio_result_never_flashes_waiting_note` |
| `test_waiting_note_appears_after_200ms_only_for_latest_request` | `pane_async_waiting_note_appears_after_200ms_only_for_latest_request` |
| `test_audio_failure_is_shown_without_waiting_for_timer` | `pane_async_audio_failure_is_shown_without_waiting_for_timer` |
| `test_gui_volume_keeps_latest_input_while_result_is_pending` | `pane_async_gui_volume_keeps_latest_input_while_result_is_pending` |
| `test_repeated_mute_keys_preserve_toggle_order_while_pending` | `pane_async_repeated_mute_keys_preserve_toggle_order_while_pending` |
| `test_hidden_pane_never_reopens_on_background_result` | `pane_async_hidden_pane_never_reopens_on_background_result` |
| `test_cold_loading_failure_and_real_no_device_are_distinct` | `pane_async_cold_loading_failure_and_real_no_device_are_distinct`(全体の音量の行は段階2) |

Python 版の `assertIn(first, pane._audio_pending)`(古い要求もまだ覚えている)は移していない。Rust 版は最新しか覚えないため(2節)。

## 11. 確かめたこと

- `cargo test`: 125件(1a-3 から 19件増えた。`pane_async_*` 8件・`pane` の知らせと上の段 9件・`pane_view` の知らせと上の段 2件)。
- 変異の確認(12/06、Claude): 13通りに壊して、12通りを捕まえた。
  - はじめは「待っている間はミュートの本当の値を出さない」が素通りした。待っている間にほかのアプリでミュートが変わったときのテストが無かったので、`mute_shows_real_value_from_refresh_while_waiting` を足して捕まえた。
  - 「準備前の空の一覧で作り直す」は、動きが変わらない変異。準備ができる前は音声の一覧がいつも空なので、守りを外しても見え方が同じになる。
- 画面に出さずに描いた画像(`examples/render_pane.rs` の4枚目): 上の段の文と、「変更を確認中です」の行が高くなるのを見た。アイコンは exe から取り出して、16・48 の大きさで暗い地・明るい地の両方に描いて見た(12/06、Claude)。
- 「変更を確認中です」・期限超過・失敗の知らせは、人の操作では起こせない遅さ・失敗のときに出るので、手確認はせずテストで確かめた。

### 手確認(12/06 PC-A 12:02〜12:10、本物の音声、ユーザー確認とログ)

Python 版の常駐を止めて、`target\debug\otosata.exe` を引数なしで起動した(ログ `start hotkey_ok=true demo=false`)。

| # | 操作 | 結果 |
|---|---|---|
| 0・1 | エクスプローラーで exe を見て、起動する | OK: exe もトレイも青いスピーカー。トレイの説明は「Otosata (Rust)  Ctrl+Shift+1」 |
| 2 | `Ctrl+Shift+1` | OK: 今のアプリの行が並び、上の段の文は出たままにならない |
| 3 | ←→ | OK: 数字と聞こえる音が一緒に変わる |
| 4 | `M` を2回 | OK: 記号と音が、ミュート → 解除 と切り替わる |
| 5 | つまみ・ミュートの記号をマウスで | OK |
| 6 | 名前の上にカーソルを置く | OK: 名前の全部がツールチップで出る |
| 7 | 固定して、Windows の音量ミキサーで音量を変える | OK: 1秒ほどでペインが追いかける |
| 8 | 固定したまま、鳴らしているアプリを閉じる | OK: 灰色と「終了」の印。開き直すと行は無い |
| 9 | Bluetooth イヤホンを切って、つなぎ直す | OK: 固まらず、つなぎ直したあとも操作が効く |
| 10 | `--toggle` | OK: 表示は 0。フォーカスを奪わずに出て、入らなければ自分から引っ込む(ログ `pane open mode=Mouse`)。手順は「2回目で消える」と書いていたが、2.5秒で引っ込むので2回目はまた開く。人のペースでは見られない書き方だった |
| 11 | スリープから起こして、開いて操作する | OK |
| 12 | エクスプローラーを再起動する | OK: 青いスピーカーがトレイに戻る(ログ `TaskbarCreated: add tray again`) |
| 13 | `--quit` | OK: 表示は 0。ログ `quit` → `audio shutdown finished` → `exit code=0` |

ログには、音量・ミュートの命令の失敗や遅れ(`audio command ...`)は1件も出なかった。
