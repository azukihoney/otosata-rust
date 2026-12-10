# 学習ノート 段階0.5 ⑥: 書き込みの試作と、IPolicyConfig を自分で書く

題材: `examples/probe_session_write.rs`(アプリ1つの音量とミュート)と `examples/probe_device_switch.rs`(既定の出力先の切り替え)。

## 1. Windows が公開していない窓口を、自分で宣言する

既定の出力先を切り替える方法は、Windows には公開されていない。SoundSwitch・EarTrumpet・pycaw は、非公開の `IPolicyConfig` という COM の窓口を使っている。Python 版も pycaw の `SetDefaultDevice` 経由でこれを使っていた。
windows crate には入っていないので、Rust 版では形を自分で書いた。

```rust
#[windows_core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
pub unsafe trait IPolicyConfig: IUnknown {
    fn GetMixFormat(&self, device: PCWSTR, format: *mut *mut c_void) -> HRESULT;
    ...(全部で 10 個)
    pub fn SetDefaultEndpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
    fn SetEndpointVisibility(&self, device: PCWSTR, visible: i32) -> HRESULT;
}
```

- `trait` は「この形の関数を持っている」という約束(Python の抽象クラスやプロトコルに近い)。
- `#[windows_core::interface("…")]` は、この trait から COM の窓口を作るマクロ。`"…"` が窓口の ID(IID)。
- `: IUnknown` は「COM の基本の窓口を引き継ぐ」。
- **使うのは `SetDefaultEndpoint` だけなのに、前の 10 個も書いている。** COM の関数は、名前ではなく**何番目か**で呼ばれる(関数の表の 11 番目)。前の 10 個を省くと、別の関数を呼んでしまう。前の関数の引数の型は使わないので、`*mut c_void`(何かへのポインタ)で済ませた。
- 作るときは、クラスの ID(`PolicyConfigClient`)を指定して `CoCreateInstance` する。ここは公開されている窓口と同じ。

## 2. コンパイルで3回止まった

1. **`cannot find windows_core in the list of imported crates`** — このマクロは、作るコードの中で `windows_core` という crate を名指しで使う。`windows` crate の中にも同じものがあるが、名前が違うと見つけられない。`Cargo.toml` に `windows-core` を直接書き足して解決。
2. **`Unrecognized attribute`** — 関数名を Windows のまま(`GetMixFormat`)にすると、Rust の注意役が「関数名は小文字とアンダースコアで」と警告する。止めるために `#[allow(non_snake_case)]` を trait に付けたら、マクロがその印を知らずに止まった。
   → trait を小部屋(モジュール `mod policy { … }`)に入れて、その小部屋全体に `#![allow(non_snake_case)]` を付けた。`#![…]`(`!` つき)は「この小部屋の中全部に」という意味。
3. **`method SetDefaultEndpoint is private`** — Rust は、何も書かなければ外から使えない(非公開)。この trait は小部屋の中にあるので、外から呼ぶ関数だけ `pub fn` にした。

Python なら `class` を書けばすぐ呼べるところで、Rust は「どこから見えるか」「誰の名前か」を1つずつ決めさせてくる。どれもエラーの文がそのまま答えを指していた。

## 3. 役割が3つある既定の出力先

Windows の「既定の出力先」は、実は役割ごとに3つある。

| 役割 | 使われ方 |
|---|---|
| `eConsole`(既定) | ふつうの音 |
| `eMultimedia`(マルチメディア) | 音楽・動画 |
| `eCommunications`(通信) | 通話アプリ |

Python 版は3つともまとめて切り替えていて、Rust 版も同じにした。戻すときは、**役割ごとに元の出力先**へ戻す(通信だけ別の機器にしていた人でも、そのとおりに戻る)。

```rust
for ((role, _), id) in ROLES.iter().zip(&original) {
    set_default(&policy, id, *role)?;
}
```

`zip` は2つの並びを1つずつ組にして回す(Python の `zip` と同じ)。`((role, _), id)` は、組の形のまま名前を付けて受け取っている(ノート `let` の話の「左側に形を書ける」と同じ)。

## 4. 引数の読み方: つなげて書く

```rust
let percent = args
    .next()                                   // 2つ目の引数があれば Some("10")
    .and_then(|a| a.parse::<f32>().ok())      // 数として読めれば Some(10.0)
    .filter(|p| (0.0..=100.0).contains(p))    // 0〜100 なら残す
    .unwrap_or(DEFAULT_TEST_PERCENT);         // どこかで None になったら既定の 10
```

`Option` のまま「次へ・読めたら・範囲内なら・だめなら既定」とつないでいる。Python なら `try/except` と `if` が何段か要るところを、1本の流れで書ける。途中のどこで失敗しても `None` になって、最後の `unwrap_or` に落ちる。

## 5. 書き込みの試作の作り方

- 書き換える前の値を覚えておき、最後に必ず戻して、読み直して一致を確かめる。
- 進めるのはキー操作だけ。`Ctrl+Shift+0` を押しても、5 分たっても、元に戻してから終わる。
- 1回目の手確認で、ミュートの段の前に `Ctrl+Shift+0` が押されて終わったが、元の値に戻っていた(途中で終わっても戻る作りの確認にもなった)。

## 6. 手確認で分かったこと(12/05)

- アプリ1つの音量とミュート(mpv): 45% → 10% → ミュート → 45%・ミュートなしに戻り、読み直しも一致。ユーザーがキー操作ごとの変化を確認。
  - 最初は 30% に下げていたが、45% → 30% は耳で分かりにくかった。10% に変え、下げる先を引数で選べるようにした。
- 既定の出力先: 3つの役割とも ヘッドホン (soundcore V20i) → Speaker (Realtek(R) Audio) → ヘッドホンに戻り、読み直しも一致。
