# 学習ノート 段階0.5: 音声と SMTC を読むだけの試作

題材: `examples/probe_audio.rs`(音声セッション・音量・ミュート・メーター・出力先の一覧)と `examples/probe_smtc.rs`(SMTC の一覧と再生位置)。
Python 版では pycaw と winrt(pywinrt)が隠していた COM・WinRT の手触りが、Rust ではそのまま見える。

## 1. `examples/` という置き場所

`cargo run --example probe_audio` で動く小さなプログラム。本体(`src/`)とは別にビルドされ、配る exe には入らない。Python の `spikes\` に当たる。本体の lib(`otosata::settings` など)も使える。

## 2. `unsafe` ブロック

```rust
let default = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)? };
```

Windows の API はすべて `unsafe fn`。Rust のコンパイラは C の世界の約束(ポインタが正しいか、解放を忘れていないか)を確かめられないので、「ここは人間が責任を持つ」と `unsafe { }` で囲ってから呼ぶ。

- Python では pycaw の中で同じことをしていて、見えなかっただけ。
- 段階1a からは、`unsafe` を音声ワーカーの層に閉じ込め、外へは普通の(safe な)関数だけを見せる。`unsafe` がどこにあるかを grep すれば、気をつける場所の一覧になる。

## 3. COM の「窓口の付け替え」: `cast()`

```rust
let control = unsafe { sessions.GetSession(i)? };          // IAudioSessionControl
let control2: IAudioSessionControl2 = control.cast()?;      // PID が取れる窓口
let volume: ISimpleAudioVolume = control.cast()?;           // 音量の窓口
let meter: IAudioMeterInformation = control.cast()?;        // メーターの窓口
```

COM のオブジェクトは1つでも、用途ごとに別の窓口(interface)を持つ。Python 版の `s._ctl.QueryInterface(IAudioMeterInformation)` と同じこと。

- **変数の型を書くと、何に付け替えるかが決まる。** `let volume: ISimpleAudioVolume = control.cast()?` の `cast` は、左側の型を見て中身を決める(型推論)。Python では引数で渡していた情報が、Rust では型に乗る。
- 窓口が無ければ `Err` が返り、`?` で関数を抜ける。

## 4. COM 参照の解放は書かなくていい

Python 版の `CoreAudioBackend.close()` は、辞書を `clear()` して COM 参照を手放していた(手放さないと Windows 側の資源が残る)。
Rust では、`IAudioSessionControl2` などの変数が**スコープを抜けた時点で自動で Release される**。学習ノート0の `TempDir` と同じ仕組み(Drop)。ループの1周ごとに、その周で作った窓口は全部片付く。

## 5. 片付けを自分でするもの: Windows が確保した文字列

```rust
let raw: PWSTR = device.GetId()?;
let text = raw.to_string();
CoTaskMemFree(Some(raw.0 as _));
```

`GetId` が返すのは、Windows がメモリを確保して書いた文字列へのポインタ。これは COM 参照ではないので自動では片付かず、`CoTaskMemFree` で返す決まり。

1. Rust の `String` に写す(`to_string()`。ここで中身は Rust のものになる)
2. 元のメモリを返す
3. 写しを返す

段階1a ではこの3手を関数1つに閉じ込めて、呼ぶ側が忘れないようにする。

## 6. 「成功だけど、いいえ」: `S_OK` と `S_FALSE`

```rust
let system = unsafe { control2.IsSystemSoundsSession() } == S_OK;
```

ほとんどの API は `Result` を返すが、これは生の `HRESULT` を返す。COM では `S_OK`(0)も `S_FALSE`(1)も**成功**で、「システム音か?」の答えが「はい」なら `S_OK`、「いいえ」なら `S_FALSE`。`Result` にすると両方 `Ok` になって答えが消えるため、windows crate はこの API だけ生の値で返している。

## 7. WinRT の非同期: `join()`

```rust
let manager = Manager::RequestAsync()?.join()?;
```

`RequestAsync` は「あとで結果が届く」約束(`IAsyncOperation`)を返す。`join()` は**その場で待つ**。Python 版の `await Manager.request_async()` に当たるが、Python は asyncio のループの中で待ち、Rust の `join()` はスレッドごと止まる。

本体(段階1e)では GUI を止めないよう、SMTC 専用のスレッドで期限つきで待つ。

## 8. 文字列の種類がまた増える

| 型 | どこから来るか | Rust の String にするには |
|---|---|---|
| `PWSTR` | Win32・COM(`GetId` など) | `to_string()` → 自分で `CoTaskMemFree` |
| `HSTRING` | WinRT(`SourceAppUserModelId` など) | `to_string_lossy()`。解放は自動 |
| `String` / `&str` | Rust | — |

Python ではどれも `str` になって出てくる。Rust は「誰が確保したメモリか」で型が分かれていて、`HSTRING` は `println!` にそのまま渡せない(コンパイルエラーになる)。今回も1回それで止まった。

## 9. 試作で分かったこと

- **音声の値は Python 版と一致した。** 出力先3件と既定の印、全体の音量・ミュート、3つのセッションの PID・音量・ミュート・exe のパス。メーターの値は読んだ瞬間がずれるので近い値(0.087 と 0.090)。
- **システム音のセッションの PID が 0 ではなかった。** Windows が「システム音」と答えるセッション(識別子 `{A9EF3FD9-…}`、表示名 `AudioSrv.Dll,-202`)が、PID 5344 = Python 版 Otosata の `pythonw.exe` を名乗っていた。Python 版は「PID 0 ならシステム音」で判定しているので、「Python」の行に化けているかと思ったが、**12/05 にペインを見たら、最下部は正しく「システム音」だった**(ユーザー確認)。常駐している Otosata 自身が読むと PID 0 が返り、ほかのプロセスから読むと別の PID が返るのかもしれないが、確かめていない。Rust 版は PID に頼らず `IsSystemSoundsSession` で判定する。
- **SMTC は、この PC でいま Python 版・Rust 版の両方が失敗する。** Rust 版は `RequestAsync` が `0x80010002`(メッセージ フィルターによって呼び出しが取り消されました)。同じ一覧を Python で読んでも同じエラー。常駐中の Python 版のログにも、12/04 18:21 から `smtc: read failed (TimeoutError)` が6回出ている。Rust 側の書き方の問題ではない。
- **再起動の後(12/04 23:41)に試し直したら、SMTC も読めた。** Helium と mpv の2件で、状態(4 = 再生中)・再生位置・長さが Python 版と一致(Helium 725.0 秒 = 12:04.95、mpv 268 秒 = 4:28)。題名も取れた。前の失敗は Windows 側がつまっていただけで、Rust の書き方の問題ではなかった。Python 版の常駐のログでも、再起動後は `smtc start=True` から失敗が出ていない。
