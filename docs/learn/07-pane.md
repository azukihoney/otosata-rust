# 学習ノート 段階1a-3: ペイン(偽のデータまで)

題材: `src/pane.rs`(状態機械)、`src/pane_view.rs`(レイアウトと描くものの一覧)、`src/gdi_paint.rs`(GDI で描く)、`src/win/pane_window.rs`(Win32 の窓)、`src/win/resident.rs`(音声とペインを束ねる)、`examples/render_pane.rs`(画面に出さずに画像へ描く)。
Python 版の `pane.py` のうち、1a に入る分。

## 1. 3つに分けた

| | Python 版 | Rust 版 |
|---|---|---|
| 判断(開閉・閉じる条件・キー・待っている値) | `Pane`(QWidget)の中のメソッド | `src/pane.rs`。Windows に触らない |
| 位置と見た目 | Qt のレイアウトとスタイルシート | `src/pane_view.rs`。「描くものの一覧」を作るだけ |
| 窓・入力・描画 | Qt が肩代わり | `src/win/pane_window.rs` と `src/gdi_paint.rs` |

Python 版はウィジェットの中に判断と見た目が混ざっていた。Rust 版は、判断の部分をテストだけで確かめられる形にした(`test_pane`・`test_pin` を、Qt の画面なしで移せた)。

## 2. 状態機械は「やること」を返す

```rust
pub enum Effect {
    Show(Mode),   // 窓を出す
    Activate,     // 前面に出してキーを受ける
    Hide,         // 隠す
    Redraw,       // 描き直す
}

pub fn key(&mut self, key: Key, shift: bool, port: &mut dyn AudioPort, now: Instant) -> Vec<Effect>
```

`Pane` は Win32 を呼ばない。状態を変えて「窓にやってほしいこと」の一覧を返すだけ。窓の側は、借用を外してから、その一覧を Win32 で行う:

```rust
let effects = with_ui(|u| u.pane.key(key, shift, &mut u.audio, now)).unwrap_or_default();
run_effects(effects);   // ← ここでは借りていない
```

学習ノート03の「借りている間に SetWindowPos を呼ぶと、wndproc が呼び返されて二重に借りて落ちる」を、形で防いでいる。

時間も引数で渡す(`now: Instant`)。テストでは、時間を好きなだけ進められる(`t.wait(250)` で 250ms 後の世界)。Python 版のテストは `QTest.qWait(250)` で本当に待っていた。

## 3. trait で音声の窓口を差し替える

```rust
pub trait AudioPort {
    fn apps(&self) -> &[AppInfo];
    fn request(&mut self, op: Op, key: &str) -> u64;
    fn poll_state(&mut self);
}
impl AudioPort for AudioService { ... }
```

本番では `AudioService`(音声のワーカー)、テストでは命令をその場で効かせる偽物(`FakePort`)。`&mut dyn AudioPort` は「AudioPort の約束を守る何かを、書き換えられる形で借りる」。ノート06の `Box<dyn Backend>` が「持つ」のに対して、こちらは「借りる」。

## 4. 待っている値は上書きしない

←→ を押すと、つまみはすぐ動く。ワーカーの結果はあとから来る。その間に、頼む前に取った古い値が届くことがある。

```rust
pending_volume: HashMap<String, (u64, i32)>,   // 行 → (要求 ID, 値)
```

結果を待っている行は、届いた値で上書きしない。**最新の要求 ID** の結果が届いたら待ちを外して、本当の値で表示し直す。古い要求の結果では外さない(テスト `old_result_does_not_release_newer_pending_value`)。

## 5. 描画とクリックの判定を同じ計算から

```rust
let l = layout(&pane, w, h, dpi);      // 行・ボタン・スライダーの位置
let list = draw_list(&pane, &l, &colors);   // 描くもの
hit_test(&l, x, y)                     // 押した場所
```

Codex の指摘どおり、位置の計算は `layout` の1か所だけ。テスト `hit_test_uses_the_same_layout_as_drawing` は、「描いたつまみの真ん中を押すと、そのつまみの値になる」を確かめている。

寸法は論理ピクセル(拡大率 100% のとき)で決めて、`scale(値, dpi)` で物理ピクセルにする。150% なら行の高さ 52 → 78。

## 6. 描くものの一覧

```rust
pub enum Draw {
    Fill { rect, color },
    Round { rect, radius, color },
    Frame { rect, radius, color },
    Ellipse { rect, color },
    Text { rect, text, color, font, align },
    Clip(Option<Rect>),
}
```

一覧はただのデータなので、テストで中身を調べられる。Python 版の `test_unfilled_bar_matches_panel_background` は画面を画像にして画素の色を見ていた。Rust 版は「その点に最後に描かれるものの色」を一覧から求めて、背景の色と同じかを見る(`style_unfilled_side_is_panel_background`)。

GDI で描く側(`gdi_paint.rs`)は、一覧を上から順に描くだけ。常駐の窓と、画面に出さずに画像へ描く `examples/render_pane.rs` の両方が同じものを使う。

## 7. GDI の資源の持ち主

- **フォント**は `Fonts` が持ち、DPI が変わったときだけ作り直す。`Drop` で返す(試作は描くたびに作って捨てていた)。
- **ブラシ・ペン**は描くたびに作って、その場で返す(数が少ないので持ち回さない)。
- **裏の画面**(メモリ DC とビットマップ)は描くたびに作り、全部描いてから1回で窓へ写す(ちらつき防止)。

窓の形(リージョン)は `SetWindowRgn` に渡したら Windows の持ち物になるので、自分では返さない。

## 8. 滑り出しは窓の形で

Python 版は、透明な窓の中で板を動かしていた。Rust 版は窓を動かさずに、**見えている幅だけを窓の形にして**、中身を左へずらして描く。

```rust
let visible_w = (u.w as f32 * u.pane.slide_visible(now)).round() as i32;
SetWindowRgn(hwnd, Some(CreateRectRgn(0, 0, visible_w, h)), false);
// 描くとき: BitBlt(hdc, visible_w - w, 0, ...)
```

窓ごと動かすと、左隣のモニタへはみ出す。動き方は Python 版と同じ(開くときは OutCubic で 160ms、閉じるときは InCubic で 130ms)。

## 9. DPI は置いた窓から

```rust
SetWindowPos(hwnd, ..., work.left, work.top, 1, 1, SWP_NOACTIVATE);   // 隠したまま、目的のモニタへ
let dpi = GetDpiForWindow(hwnd);
let rect = pane_rect(work, dpi);
```

Codex の指摘どおり、`GetDpiForMonitor` ではなく、目的のモニタへ置いた窓の DPI を使う。`WM_DPICHANGED` では、フォント・窓の大きさ・一覧の高さをまとめて直す。

## 10. ボタンの絵(12/06 ユーザー決定)

GDI ではカラーの絵文字が出せない。Windows 11 の **Segoe Fluent Icons** の記号にした(スピーカー `E767`・ミュート `E74F`・ピン `E718`・固定中 `E840`)。Windows 11 の音量の画面と同じ系統の見た目。

## 11. 終わり方

常駐の `quit()` は、ペインを隠して音声のワーカーに後始末を頼むだけ。`ShutdownFinished(true)` が届いてから、窓とトレイとホットキーを片付けて終わる。`false` なら常駐を続けて、トレイから知らせる(Python 版と同じ)。

ワーカーからの合図は `PostMessageW` で制御用の窓へ積むだけ。`HWND` はスレッドをまたげない型なので、数(`usize`)にして持ち出し、向こうで `HWND` に戻している。

## 12. 確かめたこと

- `cargo test`: 106件(このうち 1a-3 は `pane` 35件・`pane_view` 9件・`cli` の `--demo` 1件)。
  - Python から: `test_pane` 16件(画素の色の1件は `pane_view` の描くものの一覧で置き換え)、`test_pin` 10件(タブの1件は 1c)、`test_settings.StylesheetTest` 3件の置き換え。
  - 全体の音量の行・出力先の一覧・「鳴っていない」の組は 1a に無いので、並びの期待値から除いた。
- 画面に出さずに描いた画像(ライト 100%・ダーク 100%・ライト 150%)で、並び・選んでいる行・消えた行の印・ミュートの記号・📍・150% の寸法・入りきらない行の切れ方を見た(12/06、Claude)。

### 手確認(12/06 PC-A 01:39〜01:52、`--demo`、ユーザー確認とログ)

| # | 操作 | 結果 |
|---|---|---|
| 準備 | Python 版を止めて `--demo` で起動 | OK(ログ `start hotkey_ok=true demo=true`) |
| 1 | `Ctrl+Shift+1` | OK: 左端から滑り出て、5行・Helium を選んでいる |
| 2 | ↓↑・←→・M | OK |
| 3 | ミュートの記号・つまみ・名前を押す | OK |
| 4 | つまみを掴んだまま外へ出る → 離す | OK: 掴んでいる間は閉じず、離すと閉じた |
| 5 | 📍固定 → 外へ出てほかの窓を押す → `Ctrl+Shift+1` | OK |
| 6 | 固定なしでほかの窓を押す | OK: 閉じた |
| 7 | `--toggle` でカーソルを入れない | OK: フォーカスを奪わず、約2.5秒で閉じた(ログ `pane open mode=Mouse dpi=96 rect=(0,0 320x1392)`) |
| 8 | `--toggle` → 入ってつまみを動かす → 出る | OK |
| 9 | 拡大率の違うモニタ | 実施なし(2枚とも同じ拡大率)。1b の手確認の候補として残す |
| 10 | `--quit` | OK: ログ `quit` → `audio shutdown finished` → `exit code=0` |

## 13. まだのこと(1a-4 で)

- 本物の Core Audio で動かす(`--demo` を付けずに起動)。音量・ミュートの書き込みの手確認。
- exe のアイコン(いまは仮の記号)。
- 「変更を確認中です」(200ms 待っても結果が来ないとき)・失敗の知らせ。
- 移すテスト: `test_audio_worker` の `PaneAsyncTest` のうち 1a の分(計画の 1a の表)。
- 入りきらない名前のツールチップ(SPEC §4 sol#17)。
