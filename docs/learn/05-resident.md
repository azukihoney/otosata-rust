# 学習ノート 段階1a-1: 常駐の土台

題材: `src/cli.rs`(起動の判断。テストあり)、`src/main.rs`(入口)、`src/win/instance.rs`(二重起動と命令の送信)、`src/win/resident.rs`(制御用の窓・トレイ・ホットキー)、`src/win/placeholder.rs`(仮の窓)、`src/win/log.rs`。

## 1. Python 版との対応

| Python 版(`app.py`) | Rust 版 |
|---|---|
| `QLocalServer` を立てる/`QLocalSocket` でつなげたら常駐あり | 名前付きミューテックス `Local\OtosataRust.Instance` を作ってみる。すでにあれば常駐あり |
| ソケットに `"toggle"` / `"quit"` の文字を書く | 見えない制御用の窓を窓クラスで探し、命令番号を `SendMessageTimeoutW` で送る |
| `HotkeyWindow`(見えない QWidget)で `WM_HOTKEY` | 制御用の窓が `WM_HOTKEY` も受ける |
| `QSystemTrayIcon` | `Shell_NotifyIconW` を直接呼ぶ |
| `app.exec()` | `GetMessageW` のループを自分で回す |
| `return 1`(`main` の戻り値が終了コード) | `fn main() -> ExitCode` |

Python 版は「つなげるか」で判定するので、2つをほぼ同時に起動すると両方が常駐になる。ミューテックスは OS が1つしか作らせないので、同時でも片方だけになる。

## 2. 判断は lib、呼び出しは bin

`src/cli.rs` は Windows を一切呼ばない。「頼みごと(`Request`)」と「探した結果(`Lookup`)」から「どうするか(`Outcome`)」を返すだけ。

```rust
pub fn outcome(request: Request, lookup: Lookup) -> Outcome {
    match (request, lookup) {
        (Request::Run, Lookup::NotRunning) => Outcome::Resident,
        (Request::Toggle | Request::Quit, Lookup::NotRunning) => Outcome::Exit(EXIT_NOT_RUNNING),
        (_, Lookup::Delivered) => Outcome::Exit(EXIT_OK),
        (_, Lookup::NoWindow | Lookup::Timeout | Lookup::Refused(_) | Lookup::NoAck) => {
            Outcome::Exit(EXIT_UNREACHABLE)
        }
    }
}
```

- **組 `(a, b)` で match する。** 2つの値の組み合わせの表を、そのまま書ける。Python の `match (a, b): case (...)` と同じ形だが、Rust は**全部の組み合わせを書いたかをコンパイラが確かめる**。`Lookup` に新しい種類を足すと、ここを直すまでビルドが通らない。
- `Request::Toggle | Request::Quit` の `|` は「どちらか」。`Lookup::Refused(_)` の `_` は「中の数は何でもよい」。
- `_` だけの腕を最後に置けば短く書けるが、それをすると上の「足し忘れをコンパイラが教えてくれる」が効かなくなる。だから最後の腕も種類を並べてある。

`main.rs` は、Windows に聞いた結果を `Lookup` にして `outcome` に渡し、返ってきたとおりにするだけ。テストは `outcome` に対して書けば済む(10件)。

## 3. 持ち主が片付ける: `Drop`

```rust
pub struct InstanceGuard(HANDLE);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe { let _ = CloseHandle(self.0); }
    }
}
```

ミューテックスのハンドルを包んだ型。**この値が無くなるとき、Rust が自動で `drop` を呼ぶ。** Python の `with` に近いが、`with` のブロックを書かなくても、変数の寿命が終わるところで必ず呼ばれる。

`main.rs` では、常駐している間ずっと持つ:

```rust
let code = win::resident::run();   // 常駐が終わるまで戻らない
drop(guard);                       // ここで初めて閉じる = ほかの起動が「常駐なし」と分かる
```

`drop(guard)` は書かなくても関数の終わりで閉じるが、「ここまで持つ」と読めるように書いてある。

`acquire()` が返すのは `Option<InstanceGuard>`。最初の1つなら `Some(guard)`、すでにあれば `None`。`None` のときはハンドルをその場で閉じているので、持ち主のいないハンドルが残らない。

## 4. 送り手を待たせない: SendMessage と PostMessage

2つ目の起動は `SendMessageTimeoutW` で送る。これは**相手が返事をするまで待つ**送り方(期限は 2 秒)。常駐の側はこうしている:

```rust
WM_REMOTE => {
    let Some(cmd) = RemoteCommand::from_code(wparam.0) else { return LRESULT(0) };
    PostMessageW(Some(hwnd), WM_DO, wparam, LPARAM(0));   // 自分宛てに積み直す
    return LRESULT(ACK as isize);                          // すぐ返事
}
WM_DO => match RemoteCommand::from_code(wparam.0) { ... }  // 中身はこっちで
```

`PostMessageW` は**積むだけで待たない**送り方。返事を先に返してから、中身(開閉や終了)を行う。こうすると、終了に時間がかかるようになっても(段階1a-2 で音声の後始末を待つ)、送り手は待たされない。

返事は `ACK`(`0x4F544F53`、"OTOS")。0 にしないのは、「Otosata ではない窓が 0 を返した」「失敗した」と区別するため。

**届いたか分からないときは送り直さない。** `toggle` が2回届くと、開いて閉じて元に戻ってしまうから。終了コード 3 で終わる。

## 5. `let ... else`

```rust
let Some(cmd) = RemoteCommand::from_code(wparam.0) else {
    return LRESULT(0);
};
// ここから下では cmd は RemoteCommand(Option ではない)
```

「形が合えば取り出して続ける、合わなければ `else` の中で抜ける」。Python なら `cmd = ...; if cmd is None: return 0` の2行。Rust は `else` の中で必ず抜けないと(return・break など)ビルドが通らないので、取り出し損ねたまま進むことが無い。

## 6. 符号の付いた座標の取り出し: `as i16 as i32`

トレイの右クリックでは、メニューを出す位置が `wParam` の下位16ビット(x)と上位16ビット(y)に入って届く。

```rust
let x = (wparam.0 & 0xFFFF) as i16 as i32;
```

左にある2枚目のモニタでは x が負になる(SPEC §2)。16ビットの `0xFFFF` は、そのまま数にすると 65535 だが、**符号付きの16ビット(`i16`)として読むと -1**。いったん `i16` にしてから `i32` に広げると、負の数のまま広がる。`as i32` だけだと 65535 になってしまう。

## 7. 3通りの答え: `GetMessageW`

```rust
match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
    -1 => { /* エラー: ログに書いて終わる */ }
    0 => return EXIT_OK,              // WM_QUIT が来た
    _ => { TranslateMessage(..); DispatchMessageW(..); }
}
```

`GetMessageW` の戻り値は「真か偽か」ではなく、正・0・-1 の3通り。試作は `.as_bool()` で受けていて、-1(エラー)も「真」として回り続ける形だった(Codex の指摘)。本番は3つに分けた。エラーで抜けたときも、そのあとの `release()` でトレイとホットキーを外す。

## 8. 小さな決まりごと

- `#![windows_subsystem = "windows"]`(`main.rs` の先頭): コンソールの黒い窓を出さない。Python 版を `pythonw` で動かすのと同じ。代わりに、ログは exe の隣の `logs\otosata.log` に書く。
- ホットキーは Python 版と同じ `Ctrl+Shift+1`。**取れなければ常駐しない**(メッセージを出して終了コード 4)。Rust 版のミューテックスは Python 版を知らないので、Python 版が動いていることにはここで気づく。Python 版は取れなくても警告だけで続けていた(ほかのアプリと取り合ったとき用)が、Rust 版は Python 版と同時に動くのを防ぐほうを選んだ(計画 1a-1)。
- 制御用の窓は、メッセージ専用の窓(`HWND_MESSAGE`)ではなく、見えないトップレベルの窓にした。Explorer が作り直されたときの `TaskbarCreated` は全部の窓に配られる知らせで、メッセージ専用の窓には届かないため。これを受けてトレイのアイコンを足し直す。
- ミューテックスの名前に、Codex が勧めたユーザーの SID は入れていない。`Local\` がログオンのセッションごとの置き場なので、同じ画面で別のユーザーとして動かす(`runas`)場合しか重ならない。
- 仮の窓(`placeholder.rs`)は、開閉が届いたことを目で見るためだけのもの。DPI の取り方やフォントの作り方は試作のままで、1a-3 の本物のペインで作り直す。

## 9. 確かめたこと

- `cargo test`: 33件(このうち `cli` が 9件、`geometry` の負の数の丸めが 1件)。
- `scale()` の回帰テストは、直す前の式に戻すと落ちる(12/05 確認)。
- `cli.rs` をわざと6通りに壊して、全部テストで捕まった(`--toggle` が `--quit` より強い・知らない引数を無視・引数なしで終了を送る・命令番号の入れ違い・常駐なしの `--toggle` が 0・届かないのに2つ目の常駐を始める)。
- 常駐していないときの実行(12/05、Claude): `--toggle` → 1、`--quit` → 1、`--bogus` → 2 とログの1行。

## 10. 手確認(12/05 PC-A、すべて OK)

Python 版の常駐を止めてから行う。終わったら Python 版を戻す。exe は `%USERPROFILE%\Work\otosata-rust\target\debug\otosata.exe`。各手順は、前の手順の結果を見てから自分のペースで進めてよい。

常駐を始めるとき(手順0・1)は、エクスプローラーで exe をダブルクリックする(ターミナルから起動すると、常駐が終わるまでターミナルが戻らないため)。2つ目の起動(手順5・6・9・10)は、送ってすぐ終わるのでターミナルからでよい。

0. **Python 版を動かしたまま**、Rust 版の exe をダブルクリックする。
   - OK: 「Ctrl+Shift+1 を登録できませんでした」の知らせが出る。OK を押すと終わる(トレイに Rust 版のアイコンは増えない)→ 次へ
   - NG: 知らせが出ない/Rust 版のアイコンが増える → 止まって教えて
1. Python 版の常駐をトレイから終了し、Rust 版の exe をもう一度ダブルクリックする。
   - OK: トレイに白い四角のアプリのアイコンが1つ増え、乗せると「Otosata (Rust)  Ctrl+Shift+1」と出る → 次へ
   - NG: アイコンが出ない → 止まって教えて
2. `Ctrl+Shift+1` を押す。
   - OK: 画面の左端に暗い紺の縦長の窓が出て、「ホットキー・トレイから」と書いてある → 次へ
   - NG: 何も出ない → 止まって教えて
3. `Esc` を押す。次に、もう一度 `Ctrl+Shift+1` を押して出し、もう一度 `Ctrl+Shift+1` を押す。
   - OK: Esc で消える。2回目の `Ctrl+Shift+1` でも消える → 次へ
   - NG: 消えない → 止まって教えて
4. トレイのアイコンを左クリックし、もう一度左クリックする。
   - OK: 1回目で窓が出て、2回目で消える → 次へ
   - NG: 変わらない → 止まって教えて
5. ターミナルで `--toggle` を付けて起動する(`! ~/Work/otosata-rust/target/debug/otosata.exe --toggle; echo $?`)。
   - OK: 窓が出て「--toggle・2回目の起動から」と書いてあり、表示は `0`。フォーカスはターミナルに残っている → 次へ
   - NG: 窓が出ない/0 以外 → 止まって教えて
6. 引数なしでもう一度起動する(`! ~/Work/otosata-rust/target/debug/otosata.exe; echo $?`)。
   - OK: 窓が消え、表示は `0`。トレイのアイコンは1つのまま → 次へ
   - NG: アイコンが2つになる/窓が変わらない → 止まって教えて
7. タスクマネージャーで「エクスプローラー」を再起動する。
   - OK: タスクバーが戻ったあと、Rust 版のアイコンもトレイに戻る → 次へ
   - NG: アイコンが戻らない → 止まって教えて
8. トレイのアイコンを右クリックする。
   - OK: 「開く / 閉じる」「終了」のメニューが出る。メニューの外を押すと消える → 次へ
   - NG: メニューが出ない/外を押しても消えない → 止まって教えて
9. `--quit` を付けて起動する(`! ~/Work/otosata-rust/target/debug/otosata.exe --quit; echo $?`)。
   - OK: 表示は `0` で、トレイのアイコンが消える → 次へ
   - NG: アイコンが残る → 止まって教えて
10. もう一度 `--quit` を付けて起動する。
    - OK: 表示は `1`(常駐がいない)→ 終わり。Python 版の常駐を戻す
    - NG: 1 以外 → 教えて

メニューの「終了」は、9 の代わりに使ってもよい(どちらも同じ終わり方)。

### 結果(12/05 PC-A 23:0x〜23:40、ユーザー確認とログ)

- 0〜10 すべて OK。
- 0: Python 版の常駐が動いているあいだは、Rust 版はホットキーが取れずに知らせを出して終わった(Python 版と同時に動かない作りの確認)。
- 5・6: ログに `remote: ToggleMouse` → `toggle by=Mouse` → `second launch Toggle/Run: Delivered -> exit 0` が残った。引数なしの2回目の起動でも otosata.exe は1つのまま。
- 7: ログに `TaskbarCreated: add tray again`(23:25:42)。
- 9・10: `remote: Quit` → `exit code=0` のあとプロセスが無くなり、もう一度の `--quit` は 1。
