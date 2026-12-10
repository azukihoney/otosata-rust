# 学習ノート 段階0.5 ⑤: フォーカスを奪わない窓

題材: `src/geometry.rs`(位置と大きさ)と `examples/probe_pane_window.rs`(Win32 の窓)。
Python 版では Qt が隠していた「窓を作る・メッセージを受ける・描く」が、全部見える。

## 1. Qt が肩代わりしていたもの

| Python 版(Qt) | Rust 版(Win32 直書き) |
|---|---|
| `QWidget()` を作る | 窓の種類を登録(`RegisterClassW`)→ 窓を作る(`CreateWindowExW`) |
| `app.exec()` | メッセージループ(`GetMessageW` → `DispatchMessageW`)を自分で回す |
| `keyPressEvent` などのメソッドを上書き | 1つの関数(`wndproc`)が、全部のメッセージを `match` で振り分ける |
| `QTimer` | `SetTimer` → `WM_TIMER` が届く |
| `QPainter` で描く | `WM_PAINT` で `BeginPaint` → GDI で描く → `EndPaint` |
| 論理座標(Qt が拡大率を掛ける) | 物理ピクセル。拡大率は自分で掛ける |

量は増えるが、何が起きているかが全部見える。Orbit の Rust 版と同じ作り。

## 2. 構造体の「残りは既定値で」: `..Default::default()`

```rust
let wc = WNDCLASSW {
    lpfnWndProc: Some(wndproc),
    hInstance: instance.into(),
    lpszClassName: class,
    hCursor: LoadCursorW(None, IDC_ARROW)?,
    ..Default::default()
};
```

`WNDCLASSW` には項目が10個あるが、使う4つだけ書いて、残りは `..Default::default()`(全部 0)で埋める。Python のキーワード引数で「指定しないものは既定値」と書くのに近い。

## 3. 全部のメッセージを1か所で: `match` とガード

```rust
match msg {
    WM_TIMER if wparam.0 == TIMER_TICK => on_tick(hwnd),
    WM_TIMER if wparam.0 == TIMER_CHECK => on_check(hwnd),
    WM_HOTKEY if wparam.0 as i32 == HOTKEY_KEY => show(hwnd, Mode::Key),
    WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE.0 => { ... }
    ...
    _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
}
```

- 同じ `WM_TIMER` でも、`if` のガードで「どのタイマーか」まで分けて書ける。
- 最後の `_` は「それ以外全部」。自分で扱わないメッセージは Windows の既定の処理(`DefWindowProcW`)へ回す。これを忘れると、窓が動かせない・閉じられないなど、変な窓になる。

## 4. 文字列の代わりに enum: `Mode`

```rust
enum Mode { Hidden, Mouse, Key }
```

Python 版は `MODE_KEY = "key"` のような文字列で状態を持っていた。打ち間違い(`"kye"`)は実行するまで気づけない。
Rust の enum は、取りうる値が3つだと型で決まっていて、`match` で1つでも書き忘れるとコンパイルが通らない(`on_check` の `Mode::Hidden => return` がそれ)。

## 5. RefCell の落とし穴: 借りたまま Windows を呼ばない

ノート02 で、`RefCell` は「書き換え中にもう一度借りようとしたら、その場で止まる」と書いた。窓ではこれが実際に起きうる。

```rust
// だめな例
with_state(|s| {
    s.mode = Mode::Key;
    SetForegroundWindow(hwnd);   // ← この中で Windows が wndproc を「その場で」呼ぶ(WM_ACTIVATE など)
});                              //    wndproc がまた with_state → 二重に借りて止まる
```

`SetWindowPos`・`SetForegroundWindow`・`ShowWindow` などは、返ってくる前に `wndproc` を呼び返すことがある。だから `show()` は2つに分けている。

1. `with_state` の中: 状態を書き換えるだけ(Windows を呼ばない)
2. `with_state` を抜けてから: `SetWindowPos` などを呼ぶ

Python + Qt でも同じことは起きるが、Python は止まらずに**黙って変な状態になる**。Rust は止まってくれるので、すぐ気づける。Orbit の AGENTS.md の「RefCell 外へ保留」もこの話。

## 6. 汎用の関数: `with_state<R>`

```rust
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

let (mode, before) = with_state(|s| (s.mode, s.foreground_before))?;
with_state(|s| s.dpi = dpi);
```

- `<R>` は「返す型は呼ぶ側が決める」という印(ジェネリクス)。2つ組を返しても、何も返さなくても、同じ関数が使える。
- `impl FnOnce(&mut State) -> R` は「State を書き換えられる形で借りて、R を返すクロージャなら何でも」。
- Python なら型を気にせず書けるところを、Rust は「どんな形の関数を受け取るか」まで書く。その代わり、間違った形を渡すとコンパイルで止まる。

## 7. 自分で片付けるもの: GDI のペンや文字

```rust
let font = CreateFontW(...);
let old = SelectObject(hdc, font.into());
DrawTextW(...);
SelectObject(hdc, old);
let _ = DeleteObject(font.into());
```

ノート01 で「COM の参照は変数が消えると自動で片付く」と書いたが、**GDI の文字(フォント)やブラシは自動では片付かない**。`DeleteObject` を忘れると、描くたびに Windows の資源が減っていき、長く動かすと描けなくなる(Orbit の AGENTS.md にも「GDI のフォント・ブラシ…を解放する」とある)。
段階1a ではこれも Drop で自動にする小さな型を作る。

## 8. 位置と大きさは Windows なしでテスト

`src/geometry.rs` の `pane_rect(作業領域, DPI)` は、数を受け取って数を返すだけ。拡大率 125%・150%・200%、メインの左にあるモニタ(座標が負)、狭い作業領域をテストしている。
この PC は2枚とも拡大率 100% なので、**拡大率の違うモニタは手確認できない**。代わりにテストで押さえておく。

```rust
((logical as i64 * dpi + base / 2) / base) as i32
```

掛け算の途中だけ `i64`(大きい整数)にしている。`i32` のままだと、大きな値で桁あふれしうる。Python の整数はいくらでも大きくなれるので、この気づかいが要らない。

## 9. 手確認で分かったこと(12/04)

- マウスのつもり(`Ctrl+Shift+8`): カーソルのあるモニタの作業領域の左端に、上から下まで出た(1枚目 320×1392、2枚目 320×1032)。出た後も前面はメモ帳のまま。窓をクリックしてもメモ帳に文字が入った(フォーカスを奪わない)。
- キーのつもり(`Ctrl+Shift+9`): この窓が前面になり、Esc で消えた。ほかの窓をクリックしても消えた。
- DPI は2枚とも 96。
- 1回目の試作は「5・20・35 秒後に勝手に出て 5 秒で消える」時間割で、手順を読んでいる間に過ぎてしまった。キーで出す形に直した。
