# 学習ノート 段階1a-2: 音声ワーカーと Core Audio の backend

題材: `src/audio.rs`(行へのまとめ方)、`src/audio_worker.rs`(ワーカーと GUI の窓口)、`src/audio_worker/tests.rs`(Python のテストの移植)、`src/audio_demo.rs`(架空のアプリ)。
Python 版の `audio.py` の前半と `audio_worker.py` の、ソロ・出力先・タブに関係しない部分。本物の Core Audio の backend(`src/core_audio.rs`)は10章。

## 1. 全体の形

```
GUI のスレッド                         ワーカーのスレッド("otosata-audio")
AudioService                           run_worker
  request()/poll() ── commands ──▶      キューから1つ取る → 期限を確かめる → Backend を呼ぶ
                    (Mutex+Condvar)
  pump() ◀────────── results ───────    結果を積む → notify()(本番は PostMessageW で合図だけ)
   └ AudioEvent の一覧を返す
```

| Python 版 | Rust 版 |
|---|---|
| `threading.Condition` と `deque` | `Mutex<VecDeque<..>>` と `Condvar` |
| `Signal(object)` で結果を GUI へ | 結果を `results` に積み、`notify()` で合図。GUI は `pump()` で受け取る |
| `commandResult.emit(...)` などの Signal | `pump()` が返す `Vec<AudioEvent>` |
| `QTimer` の見張り(50ms) | `pump()` の中で期限を確かめる(GUI は 50ms ごとにも呼ぶ) |
| 例外(ValueError とそれ以外) | `Result` と `ExecError::Rejected` / `ExecError::Unknown` |

Signal の代わりに「出来事の一覧を返す」形にしたので、テストは `pump()` の戻り値を見るだけで済む。Qt のイベントループは要らない。

## 2. 2つの「名前」を分ける(Codex の指摘)

`AppInfo::key` は**行のまとめ方**(同じ exe なら同じ。再起動しても同じ)。`SessionValue::token` は**書き込む先**(出力先+InstanceIdentifier+通し番号。再起動した新しいセッションは別の token)。

要求には、作ったときに GUI が見ていた `(token, key)` の一覧を入れておく。ワーカーは書く直前に読み直して比べる:

```rust
if expected.is_empty() || expected != actual {
    return Err(ExecError::Rejected(ERR_SESSIONS_CHANGED.to_owned()));
}
```

`expected` と `actual` は `HashSet<&str>`。集合どうしの `!=` は、中身が同じかどうか(順番は見ない)。Python の `set` の `!=` と同じ。

## 3. trait と `Box<dyn Backend>`

```rust
pub trait Backend {
    fn capture(&mut self) -> Result<AudioFrame, String>;
    fn set_session_volume(&mut self, token: &str, volume: f32) -> Result<bool, String>;
    // ...
}
```

trait は「この関数を持っていること」という約束。Python 版の `AudioBackend(Protocol)` に近い。本物(COM)・テストの偽物(`TestBackend`)・デモ(`DemoBackend`)の3つがこの約束を守り、ワーカーはどれが来ても同じに扱う。

`Box<dyn Backend>` は「Backend の約束を守る何か(中身の型は実行するまで分からない)を、ヒープに置いて持つ」。Python ではどの変数もこうなっているので、意識することがない。

`Result<bool, String>` の3通りを使い分けている:
- `Ok(true)`: 書けた
- `Ok(false)`: 書けなかったと分かっている(セッションが消えていた など)
- `Err(..)`: 何が起きたか分からない(Python 版の例外)

## 4. `Send`: スレッドをまたいでよいもの

```rust
pub type Factory = Box<dyn FnOnce() -> Result<Box<dyn Backend>, String> + Send>;
```

- `FnOnce()`: 1回だけ呼べる関数(クロージャ)。
- `+ Send`: **別のスレッドへ渡してよい**という印。Factory は GUI のスレッドで作って、ワーカーのスレッドへ渡すので要る。
- 中身の `Box<dyn Backend>` には `Send` が付いていない。COM の参照は作ったスレッドで使うのが決まり(SPEC §1)なので、Backend は**ワーカーのスレッドの中で作って、外へ出さない**。Rust は、Backend を GUI のスレッドへ渡すコードを書くとビルドを通さない。Python 版ではこの決まりを人が守っていた(テスト `factory_calls_and_cleanup_share_worker_thread` で確かめていた)が、Rust 版ではコンパイラが守る。テストも残してある。

## 5. 共有するもの: `Arc<Mutex<..>>` と `Condvar`

```rust
struct Shared {
    commands: Mutex<VecDeque<AudioRequest>>,
    wake: Condvar,
    results: Mutex<VecDeque<Packet>>,
    notify: Box<dyn Fn() + Send + Sync>,
}
```

- `Mutex<T>`: 中身の T には、借りている(lock)間しか触れない。Python の `with lock:` と違い、**借りずに触るコードはビルドが通らない**。
- `Arc<Shared>`: 複数のスレッドで1つの Shared を持つための参照の数え方。最後の持ち主がいなくなったら片付く。
- `Condvar`: 「キューが空なら眠り、積まれたら起こされる」。Python の `Condition.wait()` / `notify()` と同じ。

ワーカーの待ち方:

```rust
loop {
    if let Some(req) = queue.pop_front() { break req; }
    queue = shared.wake.wait(queue).unwrap_or_else(|e| e.into_inner());
}
```

`wait` は借りていた queue をいったん返して眠り、起こされたらまた借りた状態で返ってくる。だから戻り値を `queue` に入れ直す。

## 6. `loop` は値を返せる

```rust
let mut p = loop {
    // ...1つ処理する...
    if stop {
        break p;          // 終了の結果を持って、ループを抜ける
    }
    shared.send(Packet::Result(Box::new(p)));
};
// ここでは p は終了の結果
```

Python なら「ループの外に `shutdown_packet = None` を置いて、中で入れて break」。Rust は `break 値` でループそのものが値になるので、「None かもしれない」変数が要らない(最初はそう書いていて、clippy に「その None は使われていない」と言われた)。

## 7. 条件をつなぐ `if let ... &&`(edition 2024)

```rust
if let (Op::Volume(_), Some(old)) = (&req.op, queue.back())
    && matches!(old.op, Op::Volume(_))
    && (&old.key, &old.endpoint, &old.targets) == (&req.key, &req.endpoint, &req.targets)
{
    superseded = queue.pop_back().map(|old| old.id);
}
```

「新しい要求が音量で、キューの末尾があって、それも音量で、同じ行・同じ書き込む先なら」。`if let` で取り出した `old` を、続く `&&` の条件でそのまま使える。**末尾しか見ない**ので、間にミュートが挟まっていれば音量どうしでもまとめない(ミュートを追い越さない)。

## 8. 12/05 に見つけた不具合: 届ける順番

キューが満杯のとき、最初は「混み合っています」の失敗をその場で反映していた。すると終了の頼みでこうなる:

1. `shutdown()` が `self.request(Op::Shutdown, "")` を呼ぶ
2. キューが満杯 → その場で失敗を反映 →「終了の失敗」なので `shutdown_id = None`・受付を再開
3. `request` から戻った `shutdown()` が `shutdown_id = Some(id)`・受付を止める ← 2 を上書き

終了の要求はどこにも無いのに「頼んである」ことになり、二度と頼み直せない。Python 版は失敗を `QTimer.singleShot(0)` で**後から**届けていたので、この順にならなかった。Rust 版も、失敗をワーカーの結果と同じ `results` に積み、次の `pump()` で届けるように直した。

見つけたきっかけは、満杯のテストの後片付け(終了)だけが 3 秒かかっていたこと。回帰テスト `service_shutdown_refused_by_full_queue_can_be_requested_again` は、直す前の版で落ちることを確かめた。

## 9. 確かめたこと

- `cargo test`: 61件(このうち段階1a-2 は 28件)。10回続けて流して、毎回全部通った(スレッドのタイミングで落ちない)。
- Python から移したテスト: `test_audio` 7件(`GroupTest` 5件・`FakeBackendTest` 2件)、`test_audio_worker` 14件(計画の 1a-2 の表のとおり)。
- 新しく書いた判断のテスト: 出力先が替わったら書かない、ミュートは読み直して確かめる、結果のたびに合図を送る、デモがワーカーで動く、満杯で断られた終了を頼み直せる(回帰)、ids の作り方、0〜1 に収める。
- 変異の確認: `audio_worker.rs` をわざと13通りに壊して、全部テストで捕まった(token の照合を外す・出力先の照合を外す・期限を見ない・取得を重ねる・キューの上限を外す・書いたあと読み直さない・成功で全部のエラーを消す・ミュートを読み直さない・後始末の失敗を成功にする・音量をまとめない・ミュートを越えてまとめる・一部の失敗を成功にする・起動の失敗で待ちを残す)。最初は「ミュートを読み直さない」がすり抜けたので、「書けたと返るのに値が変わらない」偽物を足した。

## 10. 本物の Core Audio の backend(`src/core_audio.rs`)

試作①と⑥を、本番用に作り直したもの。Python 版 `audio.py` の `CoreAudioBackend` と同じ決まりを持つ。

### 10.1 COM の参照の持ち主と、捨てる順番

```rust
pub struct CoreAudioBackend {
    enumerator: Option<IMMDeviceEnumerator>,
    sessions: HashMap<String, SessionEntry>,   // token → そのセッションの COM の参照
    meters: Vec<(String, IAudioMeterInformation)>,
    master: Option<MasterDevice>,
    com_initialized: bool,
    // ...
}
```

COM の参照(`IMMDeviceEnumerator` など)は、Rust の値として持っている間だけ生きていて、値が捨てられると自動で「もう使わない」(Release)を Windows に伝える。Python の pycaw でも同じことが裏で起きていたが、**いつ捨てられるか**は Python ではガベージコレクタ任せだった。

決まりは「**COM を終える(`CoUninitialize`)前に、参照を全部捨てる**」。だから `close()` はこの順:

```rust
fn close(&mut self) -> Result<(), String> {
    self.release_all();          // 参照を全部捨てる(enumerator も None にする)
    if self.com_initialized {
        self.com_initialized = false;
        unsafe { CoUninitialize() };
    }
    Ok(())
}
```

`enumerator` を `Option` にしてあるのは、この「先に捨てる」をするため(`None` を入れると、前の値が捨てられる)。`close()` を呼ばずに捨てられたとき(作る途中の失敗など)も `Drop` が `close()` を呼ぶ。`com_initialized` の印があるので、2回呼ばれても `CoUninitialize` は1回だけ。

### 10.2 Windows が確保した文字列を返す

```rust
fn take_co_string(raw: PWSTR) -> WinResult<String> {
    let text = raw.to_string();                       // Rust の String へ写し取る
    CoTaskMemFree(Some(raw.0 as *const c_void));      // Windows へ返す
    ...
}
```

`GetId`・`GetSessionInstanceIdentifier` などは、Windows が確保した文字列を渡してくる。受け取った側が返す決まりなので、写し取ってすぐ返す。試作では関数ごとに書いていたのを1つにまとめた。

### 10.3 ハンドルも `Drop` で閉じる

```rust
struct ProcessHandle(HANDLE);
impl Drop for ProcessHandle {
    fn drop(&mut self) { unsafe { let _ = CloseHandle(self.0); } }
}
```

ノート05のミューテックスと同じ形。途中の `?` で関数を抜けても、閉じ忘れない(試作では `CloseHandle` を手で呼んでいて、その前に抜ける道があると漏れた)。

### 10.4 1つ読めなくても、全部を失敗にしない(Codex の指摘)

```rust
for i in 0..count {
    let read = unsafe { list.GetSession(i) }
        .and_then(|control| self.read_session(&endpoint, control));
    match read {
        Ok(Some((raw, value, meter))) => { ... }   // 並べる。メーターが無くても行は出す
        Ok(None) => {}                              // Expired・終わったプロセス: 並べない
        Err(_) => complete = false,                 // 途中で消えた: 飛ばして、不完全だったと残す
    }
}
```

試作は1つでも読めないと `?` で全体が止まっていた。本番は1つずつの読み取りを `read_session` に分け、その結果を3通りに振り分ける。`.and_then(...)` は「前が `Ok` なら次を呼ぶ。`Err` ならそのまま」。

### 10.5 確かめたこと(12/05 PC-A、Claude、読み取りだけ)

`cargo run --example check_core_audio` を、試作①(`probe_audio`)と続けて流した。

- 出力先3つ・既定(ヘッドホン (soundcore V20i))・全体の音量 1.00 が一致。
- アプリの行: Helium 0.59(鳴っている)・herdr-app 0.50・システム音 0.85 が、試作①のセッションの値と一致。Helium の名前は exe の FileDescription から取れた。
- 2回読んで、3件とも同じ token のまま。
- 後始末(`ShutdownFinished(true)`)まで成功。
- 書き込み(音量・ミュート)は、1a-4 でペインとつないでから手確認する。

## 11. まだのこと

- `notify` を制御用の窓への `PostMessageW` につなぎ、`pump()` を受け口にする(1a-4)。
- 終了: 常駐の `quit()` から `AudioService::shutdown()` を呼び、`ShutdownFinished(true)` が来てから `finish_quit()` へ進む(1a-4)。
