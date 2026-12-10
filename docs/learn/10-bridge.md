# 学習ノート 段階1c-1: 拡張との通信の土台

題材: `src/bridge.rs`(受け取る形の確かめ・通信のスレッド・GUI の窓口)、`src/bridge/tests.rs`(Python の `test_bridge`)、`src/win/resident.rs`(常駐で待ち受けて、届いたものをログに書く)。
Python 版の `app/otosata/bridge.py` にあたる。タブの行(ペイン)は 1c-2 で。

## 1. 段階1c を3つに分けた(12/06)

| | 中身 | 合格の条件 |
|---|---|---|
| 1c-1 | 通信の土台(このノート) | `test_bridge` 31件が通る |
| 1c-2 | ペインのタブの行 | `test_1c_pane` 25件・`test_pin` の残り1件が通る |
| 1c-3 | つないで手確認 | いまの拡張をそのままつないで動く。拡張の読み込み直し・Helium の再起動のあとにつなぎ直す |

## 2. WebSocket は tungstenite の同期版で

Python 版は `websockets`(asyncio)を専用のスレッドで回していた。Rust 版は **tungstenite**(同期の WebSocket)を、専用のスレッド1本で回す。非同期の仕組み(tokio など)は入れなかった。相手は拡張1つだけで、1本の接続を読み書きするだけなので、スレッド1本の繰り返しで足りる。

スレッドの繰り返し(`run`):

```
loop {
    1. GUI からの頼み(命令・設定・止まれ)を全部見る        ← チャネルを try_recv
    2. 新しい接続が来ていれば受ける                          ← 待ち受けの口は「待たない」形
    3. つながっていれば、20ms だけ待って1通読む               ← 読みの期限 20ms
       つながっていなければ、20ms 眠る
}
```

命令を送るまでの遅れは最大 20ms ほど。拡張は 20 秒ごとに ping を送ってくるだけなので、この速さで足りる。

`std::sync::mpsc::channel` は「スレッドの間の郵便受け」。GUI が `tx.send(...)`、通信のスレッドが `rx.try_recv()`(無ければすぐ戻る)で取り出す。Python の `loop.call_soon_threadsafe` の代わり。

## 3. 形は「通信のスレッド」で確かめる

受け取った JSON は、通信のスレッドで形を確かめてから(`parse_tabs`)、出来上がった `TabInfo` だけを GUI へ渡す。4MB まである一覧の読み取りで、GUI を止めない。

確かめ方は Python 版と同じ:

```rust
fn int(v: Option<&Value>, what: &str) -> Result<i64, String> {
    v.and_then(Value::as_i64).ok_or_else(|| format!("{what}: int"))
}
```

- Python では `True` が `int` の仲間なので、`_int` がわざわざ bool を断っていた。serde_json の `Value` では bool と数は別の種類なので、`as_i64` は `true` に None を返す。何も書かなくても断れる。
- `7.0` も `as_i64` では None(整数でない)。Python の `json.loads("7.0")` も float なので、同じく断る。
- `d.get("currentTime", 0)`(無ければ既定、あれば確かめる)は `or_default` にまとめた。**無い** と **null** は別: 無ければ既定の 0、`null` なら断る(Python と同じ)。
- タイトルの「500 文字まで」は、バイトでなく文字で数える(`chars().take(500)`)。Rust の文字列を `&s[..500]` で切ると、日本語の途中で切れて落ちる。

Python 版のテストにある `currentTime: NaN` は移せなかった。JSON には NaN が無い(Python の json は独自に受け付ける)。拡張の `JSON.stringify(NaN)` は `null` を送るので、`null` を断ることで確かめた。

## 4. つなぐ前に Origin を確かめる

```rust
let callback = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
    match check_request(header("Origin"), header("Host"), port) {
        None => Ok(resp),
        Some(why) => { refused = Some(why); Err(403 の返事) }
    }
};
```

tungstenite は、HTTP の Upgrade を受けたところでこの関数を呼ぶ。`Err` を返すと、その返事(403)を送って断る。Python 版の `process_request` と同じ。

ここで借用の決まりにひっかかった:

```rust
let result = accept_hdr_with_config(stream, callback, ...);
if let Some(why) = refused { ... }   // ← エラー: refused はまだ借りられている
```

失敗の値(`HandshakeError`)は「やりとりの途中の状態」を抱えていて、その中に `callback` がいる。`callback` は `refused` を書き換え用に借りているので、`result` が生きている間は `refused` を読めない。`.ok()` で失敗の値を先に捨てると、借用が終わって読める:

```rust
let ws = accept_hdr_with_config(stream, callback, ...).ok();   // 失敗の値(と callback)はここで捨てる
if let Some(why) = refused { ... }                             // もう読める
```

Python ではクロージャが外の変数を書き換えても、誰も文句を言わない。Rust は「いま誰が持っているか」を型で追うので、捨てる順番を書く必要がある。

## 5. 命令の番号と期限は GUI の側で持つ

音声のワーカーと同じ分け方:

| | 通信のスレッド | GUI の窓口(`BridgeService`) |
|---|---|---|
| 持つもの | 接続・最後の設定 | 命令の番号・期限・つながっているか・拡張の版 |
| すること | 読み書き・形の確かめ | 期限を過ぎた命令を失敗にする・切れたら待っている命令を全部失敗にする |

- 切れている間の命令: スレッドが `SendFailed("disconnected")` を返す。溜めない。
- 期限を過ぎた命令の返事が遅れて届いたら、捨てる(`pending` に番号が無い)。
- 期限は命令ごと(`deadline_for`): 再生・一時停止は 5 秒(凍結したタブを起こすため)、タブのソロは 10 秒、ほかは 2 秒。
- 拡張の版が違うときは、タブのソロだけを送らず、失敗を **次の pump()** で届ける(呼んだ側が番号を覚えてから届くように。Python 版の `QTimer.singleShot(0)` と同じ考え)。

## 6. 常駐では、まずログに書くだけ

`resident.rs` で、ホットキーとフックのあとに 127.0.0.1:47613 で待ち受ける。Python 版の常駐が動いていると、口が使われていて待ち受けられない(その前にホットキーで止まるが、念のため通信なしで続ける)。

1c-1 では、届いたものをログに書くだけ: つながった・hello の版・タブの数(変わったときだけ)・拡張のログ(`ext: ...`)。ペインのタブの行は 1c-2。

## 7. 確かめたこと

- `cargo test`: 177件(1b から 32件増えた)。Python の `test_bridge` 31件(`parse_` 14・`command_deadline_` 1・`bridge_` 16)と、新しい確かめ1件。3回続けて流して、毎回通った(通信のテストは時間に左右されやすいため)。
- `BridgeTest` は Python 版と同じく、本物の受け口を空いている口(0 番を渡す)で立て、tungstenite のクライアントで拡張のふりをしてつなぐ。
- 変異の確認(12/06、Claude): 17通りに壊して、はじめ15通りを捕まえた。素通りした2通りはテストを足して捕まえた:
  - 「新しい接続が来ても古い方を閉じない」: Python 版のテストは古い接続を見ていなかった。`bridge_new_connection_replaces_old` に、古い方が閉じられたかの確かめを足した。
  - 「シークの秒数に上限を付けない」: Python 版にも上限はあったが、テストが無かった。`bridge_seek_value_is_bounded` を足した。
