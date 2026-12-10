# 学習ノート 段階0.5 ④: タスクバーのホイールのフック

題材: `src/wheel.rs`(開くかの判断)と `examples/probe_wheel_hook.rs`(本物のフック)。
Python 版 `app/otosata/hook.py` と並べて読む。

## 1. 判断と Win32 を分けた

Python 版は、判断(`should_open`)は関数に出していたが、「回し続けたら待ち時間を延ばす」はフックの関数(`_hook_proc`)の中に書かれていて、テストできなかった。
Rust 版は `WheelGate` という小さな struct に出した。

```rust
pub struct WheelGate {
    last: Option<Instant>,
}

impl WheelGate {
    pub fn on_wheel(&mut self, root_class: &str, in_tray: bool, delta: i16, now: Instant) -> bool { ... }
}
```

- 時刻 `now` を**引数でもらう**ので、テストでは「0.2 秒後」「0.4 秒後」を自由に作れる。本物のフックは `Instant::now()` を渡すだけ。
- `&mut self` なので、「この関数は `last` を書き換える」とシグネチャでわかる(ノート0の3)。
- これで、Python 版にはなかったテストが4件増えた(回し続けると延びる・トレイも延ばす・ほかの窓と下向きは数えない、など)。

## 2. 「まだ無い」を 0.0 で表さない: `Option<Instant>`

Python 版は前回の時刻を `self._last = 0.0` で始めていた。「0.0 秒に回した」と「一度も回していない」が同じ値になっていて、起動直後でも開けるのは、`time.monotonic()` がたまたま大きい数だから。

Rust 版は `Option<Instant>` で、`None` = まだ一度も回していない。

```rust
last.is_none_or(|t| now.duration_since(t) >= DEBOUNCE)
```

「None なら真。Some(t) なら、t から DEBOUNCE 経ったか」を1行で言っている。`|t| ...` はクロージャ(Python の `lambda t: ...`)。

## 3. 定数の配列と `contains`

```rust
pub const TASKBAR_CLASSES: [&str; 2] = ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"];
TASKBAR_CLASSES.contains(&class)
```

`[&str; 2]` は「文字列が**ちょうど2個**の配列」。長さまで型に入っている。Python の tuple に近いが、3個目を足すと型が変わるのでコンパイルで気づく。

## 4. Windows から呼ばれる関数: `extern "system"`

```rust
unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT { ... }
SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), module, 0)
```

- `extern "system"` は「Windows の呼び出しの約束(stdcall など)で呼ばれる関数」という印。Python 版の `ctypes.WINFUNCTYPE(...)` で包んでいたのと同じ役。
- Python 版には `self._proc = HOOKPROC(self._hook_proc)  # 参照を持ち続ける(GC で消えると落ちる)` という注意書きがあった。Rust の関数はプログラムが動いている間ずっと同じ場所にあるので、**この心配が無い**。

## 5. 生のポインタを読む

```rust
let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
```

`lparam` は「マウスの情報(MSLLHOOKSTRUCT)がある場所」を指す数値。

1. `lparam.0 as *const MSLLHOOKSTRUCT` — 数値を「MSLLHOOKSTRUCT へのポインタ」と見なす
2. `*` — その場所の中身
3. `&` — それを借りる(写さずに見るだけ)

Windows が「そこにある」と約束しているから正しい、という理屈で、コンパイラは確かめられない。だから `unsafe`。Python 版の `ctypes.cast(l_param, ctypes.POINTER(MSLLHOOKSTRUCT)).contents` と同じこと。

## 6. 符号つきの取り出し: `as` を2回

```rust
(info.mouseData >> 16) as u16 as i16
```

ホイールの量は 32 bit の上半分に、符号つき 16 bit で入っている(下向きはマイナス)。

1. `>> 16` で上半分を下へずらす
2. `as u16` で下の 16 bit だけ残す
3. `as i16` で「符号つき」として読み直す(0xFF88 → -120)

Python 版の `ctypes.c_short(info.mouseData >> 16).value` と同じ。Rust の `as` は、はみ出た分を黙って切り捨てる変換なので、使う場所は絞る。

## 7. フックの関数に自分のデータを持たせる: `thread_local!` と `RefCell`

フックの関数は Windows から呼ばれるので、引数で自分のデータ(`WheelGate` や送り口)を受け取れない。Python 版は `self._hook_proc` のように**メソッドを渡して** `self` を持ち込んでいた。

Rust 版は、そのスレッド専用の置き場に入れた。

```rust
thread_local! {
    static STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

STATE.with(|s| {
    if let Some(state) = s.borrow_mut().as_mut() {
        let open = state.gate.on_wheel(...);
    }
});
```

- `thread_local!` — スレッドごとに別々の値。低レベルのフックは**入れたスレッドで呼ばれる**ので、フックのスレッドの置き場に入れておけば、フックの関数から見える。
- `RefCell` — 「中身を書き換えるとき、ほかに誰も触っていないか」を**実行時に**確かめる箱。Rust は普段これをコンパイル時に確かめるが、Windows から呼ばれる関数のように、コンパイラが流れを追えない場所では実行時の確認に切り替える。Orbit の Rust 版の `Shared.app` も同じ仕組み。
- `borrow_mut()` — 書き換える権利を借りる。借りている間にもう一度借りようとすると、その場でエラーで止まる(静かに壊れない)。

## 8. スレッドとチャネル

```rust
let (tx, rx) = mpsc::channel();
let hook_thread = thread::spawn(move || run_hook_thread(tx, tid_tx));
...
let Ok(w) = rx.recv_timeout(left) else { continue; };
```

- `mpsc::channel()` は、片方から送って(`tx`)、もう片方で受け取る(`rx`)管。Python の `queue.Queue`、または Qt のシグナルをスレッドをまたいで送る仕組みに当たる。
- `move ||` — クロージャに `tx` を**渡してしまう**(持ち主がフックのスレッドに移る)。渡した後、メインのスレッドは `tx` を使えない。Python ではどのスレッドからでも同じ物を触れるが、Rust は「誰が持っているか」を1人に決める。
- フックの中では、表示(`println!`)をせず、チャネルに送るだけ。表示はメインのスレッドの仕事。Python 版の「フックの中では判定と通知だけ」と同じ決まりを、送る口しか持たせないことで守っている。

## 9. 手確認で分かったこと(12/04)

- タスクバーの上で上に回すと、1回の操作で「開く」は1回だけ。弾いて惰性で回したとき(5〜15ms おきに delta 600 前後が並ぶ)も、回し続けたとき(60〜180ms おき)も同じ。
- トレイ・下向き・ほかの窓では開かない。2枚目のモニタのタスクバー(`Shell_SecondaryTrayWnd`)でも開く。ブラウザのスクロールは邪魔しない(入力を横取りしていない)。
- 途中でもう一度「開く」になったのは2か所で、どちらも作りどおり: 回している間にカーソルがほかの窓(Zed)に乗って戻ったとき、上→下→上と弾いたとき。ペインが開いている間のホイールは何も変えない決まり(SPEC §3)なので、困ることはない。
- 1回目の試作は時刻を出していなかったので、この見分けがつかなかった。2回目に「前の行からの間(ms)」を足して判断できた。試作には**判断に要る値を最初から出す**。
