# 学習ノート 段階2b: アプリのソロ

題材: `src/audio_worker.rs`(`Undo`・`solo`・`restore`・`restore_one`・`SoloState`)、`src/pane.rs`(`toggle_solo`・`unsolo`・`apply_solo_look`・`choose_device_key`・`command_result`)、`src/pane_view.rs`(ソロのボタン・薄く描く `fade`)、テストは `src/audio_worker/tests.rs` の後半と `src/audio_worker/tests/solo.rs`。
Python 版の `audio_worker.py` の `Undo`・`_solo`・`restore`・`_restore_one` と、`pane.py` の `_on_solo`・`unsolo`・`_apply_solo_look`・`_on_device`(ソロ中の切り替え)にあたる。

## 1. ソロの決まり(Python 版で11月に詰めたもの)

S(またはソロのボタン)で、その行だけを鳴らす。もう一度で戻す。

1. **戻すのは、Otosata がソロのために書いたセッションだけ。** 書いたときの値(`written`)と、書く前の値(`original`)を、セッション(token)ごとに覚える(所有記録 `Undo`)。
2. **ほかで変えられた値は上書きしない。** 戻すときに読み直して、今も `written` のままなら戻す。違っていたら、だれかが変えたので書かずに記録を消す。
3. **所有記録は、確かめられた結果でだけ消す。** 書いたあとに例外・読めない、は「分からない」なので記録を残し、次の解除でもう一度読む。
4. **戻しきれなければ、ソロは解けていない。** `solo_key` を残し、ほかの行への付け替えもしない(付け替えると、前のソロの記録が戻せないまま埋もれる)。
5. **要求の後に生まれたセッションは黙らせない。** 要求を作ったときに GUI が見ていた token だけを書く。
6. **出力先を切り替える前に、ソロを解く。** 切り替えた後では元の機器のセッションが終わっていて、ミュートを戻せない(11/21 PC-A の D)。解けたときだけ切り替える。

1a〜2a のワーカーは「1回の命令 = 1回の書き込み」だった。ソロは命令をまたいで覚えておくもの(状態)を持つ、初めての命令。

## 2. 所有記録を構造体にする

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct Undo {
    pub original: bool,    // ソロの前の値(戻すときにこの値へ)
    pub written: bool,     // ソロで書いた値(今もこれなら、だれも触っていない)
    pub key: String,
    pub endpoint: String,
    pub identifier: String,
    pub generation: u64,   // どのソロ(世代)の記録か
    pub confirmed: bool,   // 書いたあと読み直して確かめた
    pub inherited: bool,   // 再起動した後のセッションへ引き継いだ(段階2c)
}
```

Python 版は `@dataclass(frozen=True)` で、書き換えるときは `replace(undo, confirmed=True)` で新しいものを作っていた。Rust では同じことを **構造体の更新の書き方** で書ける:

```rust
self.undo.insert(token, Undo { confirmed: true, ..undo });
```

`..undo` は「書いていない残りの欄は undo から持ってくる」。`undo` はここで中身ごと渡される(move)ので、その後は使えない。

所有記録の入れ物は `BTreeMap<String, Undo>`(key の順に並ぶ表)にした。Python の dict は入れた順を覚えていて、戻す順もそれで決まっていた。Rust の `HashMap` は並びが毎回変わりうるので、ログやテストが揺れないように、並びの決まっている `BTreeMap` を使った。

## 3. 3つの答え: `Ok(true)`・`Ok(false)`・`Err`

```rust
pub fn restore(&mut self) -> Result<bool, String>
```

- `Ok(true)`: 戻しきった(ソロが解けた)。
- `Ok(false)`: 戻しきれなかったと分かっている(記録は残っている)。たとえば書いたのに読み直すと違う、列挙が途中で欠けた。
- `Err(…)`: 何が起きたか分からない(戻すものがあるのに、状態を読めなかった)。

Python 版は `return True/False` と例外(`raise`)で同じ3つを分けていた。Rust には例外が無いので、`Result` の中に `bool` を入れて3つにする。呼ぶ側は `?` で「分からない」をそのまま上へ返せる:

```rust
if !self.restore().map_err(ExecError::Unknown)? {   // Err ならここで上へ返す
    return Ok(false);                                // 戻しきれない: 付け替えない
}
```

`map_err` は「`Err` の中身だけを別の型に変える」(ここでは `String` → `ExecError::Unknown`)。

## 4. `match` のガードで、消えた・変えられた・そのまま を分ける

```rust
let current = match current {
    Some(c) if c.muted == u.written => c,        // 今も書いた値のまま → 戻してよい
    other => {
        let reason = if other.is_none() { "gone" } else { "changed" };
        // 書かずに記録を消して、理由をログに残す
        self.undo.remove(token);
        return;
    }
};
```

`Some(c) if 条件` は「Some で、しかも条件が成り立つとき」(ガード)。条件に合わなかった Some と None は `other` に入る。Python 版の `if current is None or current.muted != undo.written:` を、場合分けの形で書いたもの。

## 5. ワーカーのログを GUI へ渡す

Python 版は、ワーカーのスレッドから `logging` で直接ファイルへ書いていた(`log.info("solo restore write: …")`)。Rust 版のログは常駐(bin)の側の `win/log.rs` にあり、`lib` のワーカーはファイルに触らない。そこで、エンジンはログの行をためておき(`self.log`)、結果と一緒に GUI へ渡して(`ResultPacket.log`)、GUI が `AudioEvent::Log` として書く。

```rust
p.solo = Some(SoloState::of(&engine));   // 毎回、ソロの状態も載せる
p.log = engine.take_log();               // たまったログを取り出す(std::mem::take で空にして返す)
```

これでテストからもログの中身を確かめられる(`engine_restore_log_separates_gone_from_confirmed`: 書いた後に消えたのは `result=gone` で、`result=confirmed` とは分ける。11/21 査読 R5)。

## 6. ペイン: 結果待ちの間に選ばれた出力先(R2・F1)

ペインはソロをワーカーに頼むだけで、ソロ中かどうかは結果の写し(`port.solo_key()`)で知る。だから、結果が届く前の写しは古い。

```rust
fn choose_device_key(&mut self, key: String, port, now) -> Vec<Effect> {
    if self.solo_pending() {               // ソロ・解除の結果がまだ(写しは古い)
        self.device_waiting = Some(key);   // 最後に選んだ1件だけ覚える(F1)
        return …;
    }
    if port.solo_key().is_some() {         // ソロ中: 先に解く
        self.endpoint_note = "出力先を切り替えるので、ソロを解きました".into();
        self.device_waiting = Some(key);
        self.unsolo(port, now);
        return …;
    }
    // ソロではない: 切り替えを頼む
}
```

結果が全部そろったら(`solo_ops` が空になったら)、覚えていた1件で判断し直す。解除が失敗していたら切り替えない。

「全部そろったら」を数えるために、ソロ・解除の要求は、最新でないものも含めて `solo_ops`(要求 ID → 種類)に入れておく。1a-4 から使っている「同じ行・同じ種類の最新だけ」の表(`waiting`)だけでは、S を2回押したときの1回目の結果を見落とすため。期限を過ぎた(`Pending`)は取り消しではないので、`solo_ops` から外さない。

## 7. 薄く描く: 色を背景へ寄せる

Python 版は Qt の `QGraphicsOpacityEffect`(行ごと 40% の濃さ)で薄くしていた。Rust 版は自前の描画なので、その行の「描くものの一覧」の色を、あとから背景へ寄せる:

```rust
pub fn fade(color: Rgb, bg: Rgb, opacity: f32) -> Rgb   // 0.4 なら、背景から 4 割だけ色へ寄った色

for d in &mut out[row_start..] {                         // この行の絵だけ
    set_color(d, |c| fade(c, colors.bg, SOLO_DIM_OPACITY));
}
```

- `&mut out[row_start..]` は「一覧の、この行を描き始めた所から後ろ」を書き換え用に借りる(スライス)。
- `set_color` の中の `match` は、色を持つ種類をまとめて1つの腕で書いている(`Draw::Fill { color, .. } | Draw::Round { color, .. } | … => *color = f(*color)`)。`|` で並べた形のどれでも、`color` という同じ名前で中身を借りられる。

## 8. 移したテストと、変異の確認

| Python | Rust |
|---|---|
| `EngineTest` のソロの分(13)・`test_output_change_rejects_old_master_command` | `engine_*`(`src/audio_worker/tests.rs`) |
| `test_2_master_solo` の SoloTest(10)・SoloLookTest(6、拡張なしの開き直しは同じ道なので1つに)・SoloTabTest(2) | `solo_*`・`solo_look_*`・`solo_tab_*`(`tests/solo.rs`) |
| `PaneAsyncTest` の `repeated_solo_keys_queue_toggle_and_restore`・`gui_open…` のソロの分 | `pane_async_*` |
| `test_open_regroup` の DeviceSwitchTest(5) | `device_switch_*` |
| `CoreIdentityTest.test_unused_handles_release_preserves_solo_ownership` | `core_identity_unused_handles_release_preserves_solo_ownership`(エンジンが所有記録の token を「持ち続ける」として渡すこと) |

Python の SoloTest などは、同期の FakeBackend(ペインが自分でソロを書く古い道)で書かれていた。Rust 版のペインはワーカーに頼む道しか持たないので、本物のワーカーと偽の backend で確かめた(アプリは mpv → a、spotify → b、zoom → c に置き換え)。

Python に無い確かめ(2b で書いた判断): 同じ行のソロで解ける・ソロ中に手で押した M はソロの解除で戻さない・ソロが無いときの解除は取得に失敗しても何もしない・列挙が欠けたら記録を残す・もともと黙っている行は持たない・token の中身が違えば書かない・期限を過ぎたソロも切り替えを待たせる・ブラウザ自身がソロなら手でミュートしてもタブは薄くしない。

テストは計394件(347 → 394)。変異25件のうち24件を検出(5件はテストを足す・強めてから)。1件は動きの変わらない変異(ソロの結果で写しを取り直す行。開いているときは、結果の直前に届く「値が変わった」で同じ写しを取っている)。

変異で見つかったテストの穴の例: 「解除に失敗したら切り替えない」のテストは、ペインの判断を壊すと **解除を何度も頼み直す輪** になったのに、「切り替わっていない」ことしか見ていなかったので通ってしまった。頼み直しの回数(1回)も確かめるようにした。

## 9. 手確認

2b の終わりの手確認で、本物の音声と本物の出力先の切り替えを確かめる(手順は会話で出す)。

## 10. 手確認の記録(12/06 PC-A)

0〜9 すべて OK(全体の音量の行・出力先の一覧・ソロ・解除・付け替え・ソロ中の出力先の切り替え・サウンド設定・終了)。ログ(`target\debug\logs\otosata.log`)の裏付け:

- `solo start` → `solo release` → `solo restore write … result=confirmed` が8回。戻しの失敗(`mismatch`)・分からない(`unknown`)は0件。
- 付け替え: chrome のソロの戻しと、mpv のソロの開始が同じ時刻(1つの命令の中で、戻してから付け替えている)。
- `open sound settings ok=true`、最後に解除してから `audio shutdown finished`。

出力先の切り替えそのものはログに出ていなかったので、`device switch: result=ok solo=false` の1行を足した(`engine_device_switch_is_logged_with_solo_state`)。
