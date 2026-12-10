# 学習ノート 段階2f: 終わるときの戻しと警告

題材: `src/quit.rs`(終わり方の判断 `QuitFlow`)、`src/win/resident.rs`(それを Win32 で行う)、`src/audio_worker.rs`(終わるときの警告を結果と一緒に渡す)、`src/pane/tab_solo.rs`(`Next::Quit`)、`src/pane/tabs.rs`(仮の親の引継ぎの直し)、テストは `src/quit/tests.rs`・`src/audio_worker/tests.rs` の最後・`tests/tab_solo.rs` の最後・`src/pane/tabs/tests/parent.rs`・`src/pane/playback.rs` の最後・`src/win/foreground.rs` の最後。
Python 版の `app.py` の `Controller.quit`・`_audio_shutdown_finished`・`_audio_shutdown_warning`・`_tab_solo_restore_failed`・`_finish_quit` にあたる。

## 1. 終わり方の決まり

ソロのまま常駐が終わると、ほかのアプリがミュートのまま残る。だから「終了」は、すぐには終わらない:

```
終了 → (タブの例外の途中なら)タブのミュートを戻す → ワーカーがソロを解く → 確かめられたら終わる
```

- タブの戻しに拡張が要るのに、つながっていなければ「再接続後に復元してから終了します」と知らせて、常駐を続けて待つ。
- 戻せなかった・確かめられなかったら、終わらずに知らせる。もう一度「終了」で頼み直せる。
- 戻せないかもしれないアプリがある(再起動したアプリの引継ぎが止まった など)ときは、知らせを出して **5秒だけトレイを残してから** 終わる。その間は、ホットキー・ホイール・トレイ・2回目の起動を受け付けない(知らせを読めるようにアイコンだけ残す)。

## 2. 判断を lib に出す: `QuitFlow`

Python 版のこの判断は、常駐の `Controller` の中にあった(Qt の部品を mock にして、呼ばれた順を確かめるテスト)。Rust 版の常駐(`resident.rs`)は Win32 そのものなので、テストで動かせない。1a-1 で CLI の判断を `src/cli.rs` に出したのと同じく、判断だけを `src/quit.rs` に出した:

```rust
pub enum QuitAction {
    StopTabSoloThenShutdown, ShutdownAudio, Notify(String), LogWarning(String),
    CloseInputs, CompleteNow, CompleteAfter(Duration),
}

impl QuitFlow {
    pub fn quit(&mut self, phase: TabSoloPhase, ext_ready: bool) -> Vec<QuitAction>
    pub fn shutdown_warning(&mut self, message: &str) -> Vec<QuitAction>
    pub fn shutdown_finished(&mut self, ok: bool) -> Vec<QuitAction>
    pub fn tab_solo_restored(&mut self) -> Vec<QuitAction>
    pub fn tab_solo_restore_failed(&mut self) -> Vec<QuitAction>
}
```

出来事を受けて「やること」の並びを返し、常駐はそれを順に Win32 で行う(`run_quit`)。ペインの状態機械(1a-3 の `Effect`)と同じ形。テストは、返った並びを比べるだけで済む:

```rust
assert_eq!(
    q.shutdown_finished(true),
    [CloseInputs, Notify(WARNING.to_owned()), CompleteAfter(Duration::from_millis(5000))]
);
```

Python 版のテストは「mock の呼ばれた順のうち、知らせより前に入口の止めが来ているか」を数えていた。Rust 版は並びそのものが答えなので、順番を1行で書ける。

### 直したこと: 待っている間も、ペインは使える

前の Rust 版の常駐は、「終了」を押した瞬間から(結果を待つ間も)ホットキーとホイールを捨てていた。Python 版は、入口を捨てるのは **終わり始めてから**(`_quit_finishing`)。タブの戻しを待っている間(拡張がつながるまで、長いこともある)にペインを開けないと困るので、Python 版に合わせた(`accepting_input` は終わり始めるまで true)。

## 3. 警告は結果より先に届く

ワーカーは、終了の結果を送るときに、警告(戻せないかもしれないアプリの名前)も一緒に載せる。GUI の側は、結果(`ShutdownFinished`)の前に警告(`ShutdownWarning`)を出来事として出す。`QuitFlow` は警告を覚えておき、結果が成功なら「入口を閉じる → 知らせる → 5秒待つ」を返す。失敗なら警告を捨てる(頼み直したときに、ワーカーが新しく送る)。

## 4. タブの戻しを待ってから終わる: `Next::Quit`

2e で作った「止めたあとに続けること」(`Next`)に `Quit` を足していた。止め終えたら、ペインは「終わってよい」の印(`quit_ready`)を立てるだけ。常駐は、拡張の返事を扱ったあと・50ms ごとに `take_tab_quit()` で印を取り出し、`QuitFlow` に伝える。ペインが常駐の関数を直接呼ばないので、依存の向きが「常駐 → ペイン」の一方だけになる。

## 5. 仮の親の引継ぎで落としていたもの(test_quit_browser を移して見つけた)

ブラウザの音声がまだ無い間は、タブの行の仮の親(`browser:helium`)を出し、本物の音声が現れたらその場所を引き継ぐ(1c-2)。Python 版の BrowserParentTest を移したら、Rust 版は2つを引き継いでいなかった:

- 「鳴っていない」組の中の行だったこと(`silent`)。引き継いだ行が組の外に飛び出した。
- タブの例外が指しているブラウザ(`tab_solo.browser`)。仮の親の key のままだと、ワーカーに「ブラウザを外して・黙らせて」を頼むとき、存在しない行の key になる。

```rust
let silent = self.rows[i].silent;
let mut row = PaneRow::from_app(app);
row.silent = silent;
self.rows[i] = row;
self.tab_solo_browser_renamed(BROWSER_SYNTHETIC_KEY, &app.key);
```

## 6. `test_fixes` の残り

- 再生位置の時計の10件(TabTimeTest): 1d の時計(`PlayRow`)で、そのまま全部通った。Python 版の数(行を作ったのが 100.0 秒)をそのまま使い、`Instant` に直して書いた。
- 「その exe の窓が1つのプロセスに定まるか」: 判断を `unique_pid`(窓の番号の並びと、「その exe か」を答える閉包を受ける)に出して確かめた。常駐(bin)の中のテストなので、`cargo test` の「main.rs」の側で動く。
- そのほか(拡張の版違いの表示・「still frozen」の案内・タブへ移動は返事を待ってから閉じる)は、1c・1d で移したテストにあたる。`--debug-tab-time`(診断用のログ)は Rust 版に入れていない(必要になったら足す)。

## 7. 移したテストと、変異の確認

| Python | Rust |
|---|---|
| `test_quit_browser` の QuitTest(実時間で5秒待つ1件を除く5件) | `src/quit/tests.rs` |
| 同 BrowserParentTest(ペインの窓を捨てる1件を除く8件) | `src/pane/tabs/tests/parent.rs` |
| `test_audio_worker` の `shutdown_failure_keeps_worker_and_retry_restores`・`slow_shutdown_notifies_but_never_exits_before_restore`・ControllerAsyncTest(3) | `service_shutdown_*`・`quit_*` |
| `test_reconnect_order` の終了の2件 | `quit_*`(判断は `quit/tests.rs`、ペインとの往復は `tests/tab_solo.rs`) |
| `test_solo_reborn` の `test_shutdown_warns_then_finishes_without_safe_flag` | `service_shutdown_warns_then_finishes` |
| `test_fixes` の TabTimeTest(10)・`test_unique_pid_only` | `tab_time_*`・`foreground_unique_pid_only` |

実時間で5秒待つテスト(`test_warning_real_timer_keeps_tray_then_exits`)は、`CompleteAfter(5000ms)` を返すことと、常駐がそれを `SetTimer` に渡すことに分けた(タイマーそのものは手確認で見る)。

テストは計553件(520 → 553)。変異12件をすべて検出(1件はテストを足してから: 結果を待つ間にもう一度「終了」を押しても、後始末を二重に頼まない)。

## 8. 段階2 で移したもの

これで、計画の段階2の表(`test_audio_worker` の残り・`test_2_master_solo`・`test_solo_reborn`・`test_solo_endpoint`・`test_endpoint_restore_durable`・`test_endpoint_token_reuse`・`test_open_regroup`・`test_reconnect_order`・`test_quit_browser`・`test_fixes`)の全部に、Rust 側の確かめ先がある。移さなかったもの(と理由)は、学習ノート16〜21 の各節に書いた。

## 9. 手確認(12/06 23:58〜23:59 PC-A)

段階2 全体を本物の音声・本物の拡張で確かめ、すべて OK。

- ソロ中のタブの M: ログに `tab solo phase: - -> preparing -> active`、同じタブの M で `active -> restoring -> restore_pending -> restoring`(黙らせ直してからタブの戻しを送った)→ `restore result … ok=true` → `-`。
- タブを聞いている間にソロを解く: タブの戻しが済んでから(23:59:05.539)、ソロの解除へ進んだ(23:59:05.571)。戻した3つはどれも `result=confirmed`。
- ソロのまま終了: 戻して確かめてから `audio shutdown finished ok=true`。
- 閉じたアプリがあるときの終了: `shutdown warning: Helium のミュートが残るかもしれません。アプリの行の M で外せます` を出し、トレイを5秒残して終わった。終了のあと Helium を起動すると、Windows がミュートを覚えていた(警告のとおり。Python 版と同じ)。
