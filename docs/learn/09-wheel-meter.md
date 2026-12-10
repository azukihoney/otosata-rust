# 学習ノート 段階1b: タスクバーのホイール・メーター・行のホイール

題材: `src/win/wheel_hook.rs`(フックのスレッド)、`src/win/resident.rs`・`src/win/pane_window.rs`(つなぎ込み)、`src/pane.rs`(メーターと行のホイール)、`src/pane_view.rs`(メーターの位置と描き方)。
Python 版の `hook.py`・`app.py` の `open_from_wheel`・`pane.py` の `Meter` と `AppRow.wheelEvent` にあたる。

判断の部分(`src/wheel.rs` の `should_open` と `WheelGate`)は段階0.5 で移し済み。1b はそれを常駐に入れた段階。

## 1. フックは専用のスレッドで

```
[フックのスレッド]                      [main のスレッド(GUI)]
  WH_MOUSE_LL のフック
  WheelGate で「開くか」を決める
  開くなら PostMessageW(制御用の窓, WM_WHEEL, x, y)  ──→  on_wheel(x, y)
                                                          pane_window::open_from_wheel
```

- 低レベルのマウスフックは、**入れたスレッドがメッセージを待っている間に** 呼ばれる。だから、メッセージループを回すだけのスレッドを1本作る(Python 版も同じ)。
- フックの中では、窓のクラス名を調べて `WheelGate` に聞き、`PostMessageW` を積むだけ。ログも書かない。遅いと Windows に黙って外される。
- 入力は横取りしない。必ず `CallNextHookEx` で次へ渡す。
- 下向きのホイールは、窓を調べる前に捨てる(フックの中を短く)。

Python 版は Qt の Signal で main のスレッドへ渡していた。Rust 版は、音声のワーカーと同じく、制御用の窓へ `PostMessageW` で積む。座標は wParam(x)と lParam(y)に数として載せる(負の座標もあるので、符号付きの数にしてから詰める)。

## 2. フックの関数は自分のデータを受け取れない

`hook_proc(code, wparam, lparam)` の引数は Windows が決めていて、「自分の持ち物」を渡す口が無い。そこで、そのスレッド専用の置き場に入れる:

```rust
thread_local! {
    static STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}
```

`thread_local!` は「スレッドごとに別々の箱」。フックはそれを入れたスレッドで呼ばれるので、そのスレッドの箱に `WheelGate` と知らせる先を置いておけば、`hook_proc` から取り出せる。Python 版はクラスのメソッドを `HOOKPROC(self._hook_proc)` で包んで渡していた(Python の関数はデータを抱えて渡せる)。

## 3. 止め方: スレッドへ WM_QUIT

```rust
PostThreadMessageW(self.tid, WM_QUIT, ...);   // メッセージループが抜ける → フックを外す
self.thread.take().map(|t| t.join());          // 終わるのを待つ
```

`stop(mut self)` は `self` を値で受け取る(持ち主ごと渡す)。呼んだあとは `WheelHook` が無くなるので、「止めたフックをもう一度止める」がコードの形で書けない。`Option::take()` は「中身を取り出して、空(None)を残す」。

常駐を終えるとき(`release`)は、`State` からフックを取り出して(借用を外して)から止める。止めるのはスレッドの終わりを待つ処理なので、借りたまま待たない。

## 4. どのモニタに出すか

タスクバーのホイールで開くときは、回した場所(フックが渡した x, y)のモニタに出す。`open_from_wheel` が点を覚えておき、`place_and_show` が `MonitorFromPoint` で使う。開いている(滑り込みの途中を含む)なら何もしない(Python 版と同じ)。

マウスで開いたので、フォーカスは奪わない。閉じ方(入らなければ 2.5 秒、入ってから出たら 0.4 秒)は 1a-3 で書いた状態機械のまま。

## 5. メーター

```rust
pub const METER_THRESHOLDS: [f32; 4] = [0.02, 0.12, 0.3, 0.55];
pub const METER_FALL: f32 = 0.06;

let new = value.max(row.level - METER_FALL).max(0.0);   // 上がるときはすぐ、落ちるときは 0.06 ずつ
```

- 開いている間、50ms ごとに `update_meters`。ピークの取り直しをワーカーに頼み、手元にある最新の値で棒を動かす(返事を待たない)。
- 描き直すのは、**点いている棒の数が変わった行があるときだけ**。値が少し動いただけでは描かない(50ms ごとに全部を描き直さない)。
- 消えた行は 0 へ落ちる。
- 棒の色は音量バーと同じ(設定の `bar_color` が効く)。消えている棒は線の色。

`f32::max` は「大きいほう」。Python の `max(value, level - FALL, 0.0)` を、メソッドをつないで書いている。

`AudioPort` には `poll_peaks()` と `peak(key)` を足した。どちらも **trait の中に既定の中身** を書いたので、メーターに関係しない偽物(`pane_view` のテストの Port など)は書き足さなくてよい:

```rust
fn poll_peaks(&mut self) {}
fn peak(&self, _key: &str) -> f32 { 0.0 }
```

## 6. 行の上のホイール

```rust
row.wheel_acc += delta;
let steps = row.wheel_acc / WHEEL_NOTCH;   // 120 で1目盛り。0 へ向けて切り捨て
row.wheel_acc -= steps * WHEEL_NOTCH;
```

細かく回るホイール(1回 40 など)は、行ごとにためて、120 たまったら 2% 動かす。Rust の整数の割り算は **0 へ向けて切り捨て**(-200 / 120 = -1)で、Python の `int(-200 / 120)` と同じ。Python の `//` は -2 になる(床へ切り捨て)ので、Python 版も `//` を使っていない。

`WM_MOUSEWHEEL` の位置は **画面の座標**(ほかのマウスの知らせは窓の中の座標)。`ScreenToClient` で直してから、どの行の上かを見る。行の上(ミュート・スライダーの上も含む)ならその行の音量、行の外なら一覧のスクロール(Python 版と同じ。行が一覧をほぼ埋めるので、マウスでのスクロールは行の間か下の空きで)。

## 7. 確かめたこと

- `cargo test`: 145件(1a-4 から 20件増えた)。
  - Python の `test_1b` から: `MouseModeTest` 7件(`mouse_mode_test_*`)、`KeyModeTest` 1件、`RowWheelTest` 6件(`wheel_over_slider_goes_to_row` は `pane_view` の位置の判定で)、`MeterTest` 4件(`bar_color_reaches_meter` は `pane_view` の色で)。`ShouldOpenTest` 5件は段階0.5 で移し済み。
  - Python 版は窓の属性(`WA_ShowWithoutActivating`)とタイマーの動きを見ていた。Rust 版は、返す `Effect`(`Activate` があるか)と、時間を進めた結果(閉じたか)で見る。
  - 新しく書いた決まり: メーターは 50ms ごとに動き、棒の数が変わらなければ描き直さない(`meter_moves_on_its_own_timer_while_open`)、メーターは見出しの右端(`meter_sits_right_of_badge_and_name`)。
- 変異の確認(12/06、Claude): 11通りに壊して、10通りを捕まえた。
  - はじめは「1目盛りを 1% にする」が素通りした。テストの期待値が `55 + WHEEL_STEP` と定数で書いてあり、定数ごと変わると気づけなかった(Python 版のテストも同じ書き方)。期待値を 57 / 53 と数で書き直して捕まえた。
  - 「消えた行でもホイールを受ける」は、動きの変わらない変異。音量を書く手前(`set_volume`)でも消えた行を断っているので、守りが2重になっている。
- 画面に出さずに描いた画像(`examples/render_pane.rs` の4枚目): 4本・2本・消灯のメーターと、「終了」の印の右に消灯のメーターを見た。

### 手確認(12/06 PC-A 13:09〜13:13、本物の音声、ユーザー確認とログ)

Python 版の常駐を止めて、`target\debug\otosata.exe` を引数なしで起動した(ログ `start hotkey_ok=true wheel_hook=true demo=false`)。

| # | 操作 | 結果 |
|---|---|---|
| 0 | 起動 | OK: トレイに青いスピーカー |
| 1 | メモ帳で打ちながら、タスクバーの空きでホイールを上へ | OK: 左端から出て、打った文字はメモ帳に入る(フォーカスを奪わない)。ログ `wheel at (2154,1439)` → `pane open mode=Mouse` |
| 2 | 入らずに待つ | OK: 2〜3秒で引っ込む |
| 3 | タスクバーで下向き・時計の上で上向き | OK: 出ない(ログにも `wheel at` が無い) |
| 4 | タスクバーで回し続ける | OK: 1回出るだけ。ログでは、1枚目のタスクバーで開いたのは5回で、間はどれも10秒以上 |
| 5 | 行の上でホイール | OK: 2 ずつ変わり、音も変わる。ほかの行は変わらない |
| 6 | 行の右上のメーター | OK: 音に合わせて動き、一時停止するとゆっくり下がって消える |
| 7 | 入ってから外へ出る | OK: すぐ引っ込む |
| 8 | 2枚目のタスクバーで上へ | OK: 2枚目の左端に出る(ログ `wheel at (4598,1048)` → `rect=(3440,0 320x1032)`) |
| 9 | ホイールで開いて入り、`Ctrl+Shift+1` → ↑↓ | OK: 前面になり、キーで行が動く(ログ `toggle by=Key`) |
| 10 | `--quit` のあと、タスクバーでホイール・`Ctrl+Shift+1` | OK: 表示は 0、ログ `quit` → `audio shutdown finished` → `exit code=0`。そのあとホイールでもホットキーでも何も出ない(フックもホットキーも外れている) |

`--quit` は、ユーザーの入力の先頭に空白が入ってコマンドとして動かなかったので、Claude が代わりに実行した。

拡大率の違うモニタをまたいだ表示は、機材が無いので未確認のまま(段階0.5・1a-3 から持ち越し)。
