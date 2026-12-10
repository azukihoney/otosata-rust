# 学習ノート 段階1e-2: SMTC(ブラウザ以外のアプリの再生)

題材: `src/smtc.rs`(読んだ値の計算・行との結び付け・命令の前の確かめ・ワーカーのスレッド)、`src/smtc_winrt.rs`(WinRT の本物の窓口)、`src/smtc/tests.rs`(Python の `test_1e`・`test_1e_r35` の SMTC の分)、`examples/check_smtc.rs`(本物を1回読む)。
Python 版の `app/otosata/smtc.py` にあたる。ペインに再生バーを出すのは 1e-3。

## 1. SMTC とは

Windows の「メディアの再生情報」(音量の画面やロック画面に、曲名と ▶ が出るもの)。Spotify・mpv・ブラウザなど、対応したアプリが自分の再生の状態を Windows に知らせている。Otosata はそれを読んで、アプリの行に再生バーを出し、再生・一時停止・シークを送る。

## 2. WinRT の値を、まずふつうの数にする

WinRT の時間は「100ns 単位の整数」(1秒 = 10,000,000)、時刻は「1601 年からの 100ns」。Python の winrt は `timedelta` や `datetime` に直して渡してくれていたが、Rust の windows クレートは整数のまま(`TimeSpan { duration }`・`DateTime { universal_time }`)。

そこで、WinRT から読んだらすぐ、ふつうの値の入れ物(`Timeline`)に写す:

```rust
pub struct Timeline {
    pub status: i32,         // 4 = 再生中、5 = 一時停止
    pub rate: Option<f64>,   // 再生の速さ(無いアプリがある)
    pub start: i64, pub end: i64, pub position: i64,  // 100ns 単位
    pub updated: i64,        // 位置を最後に更新した時刻(1601 年からの 100ns)
    pub can_seek: bool, pub can_play: bool, pub can_pause: bool,
}
```

計算(`read_session`)はこの入れ物だけを見るので、WinRT 無しでテストできる。Python 版のテストは `SimpleNamespace` で WinRT のふりをしていたが、Rust 版は数を並べるだけで済む。

### 位置の計算

- 位置は「最後に更新した時刻」の時点の値。再生中なら、そこからの経過 × 速さを足す(更新がまばらなアプリで止まって見えないように)。
- 更新時刻が 2001 年より前なら足さない(1601 年のまま送ってくるアプリがある)。
- 更新時刻が未来なら足さない(巻き戻さない)。
- 長さを超えない。0 より前にしない。タイムラインの始まり(`start`)が 0 でないアプリもあるので、引いてから使う。

Python 版の `ReadSessionR35Test` には「時刻の帯が付いていない更新時刻は UTC とみなす」の確かめがあった。WinRT の `DateTime` はいつも UTC なので、Rust 版ではその形がそもそも来ない。

## 3. 行との結び付けは「1対1のときだけ」

```rust
pub fn match_media(ids: &[(String, BTreeSet<String>)], media: &[MediaInfo]) -> HashMap<String, MediaInfo>
```

SMTC の出所の名前(`mpv.exe`・`Spotify.exe`・Store アプリの ID)が、行の名前の集まり(1a-2 の `ids`)にあるとき結ぶ。ただし:

- 同じ名前の SMTC が2つ(mpv を2つ開いたとき) → どちらとも結ばない
- 当てはまる行が2つ → 結ばない
- 1つの行に、別の名前の SMTC が2つ → 結ばない

違うアプリの再生バーを出す(違うアプリをシークする)より、出さないほうがよい、という決まり。

## 4. 命令の直前に、もう一度確かめる

ペインの表示は1秒ごとの読み取りなので古いことがある。送る直前に読み直して:

| 確かめ | 違ったら |
|---|---|
| その名前の SMTC がまだあるか | `gone` |
| 1つだけか | `ambiguous` |
| 曲(題名・アーティスト)が変わっていないか | `changed`(前の曲の位置を、次の曲へ送らない) |
| アプリの能力の印(再生できる・一時停止できる・シークできる) | `refused`・`not seekable` |

再生/一時停止の切り替え(`Toggle`)の向きも、ここで読んだ本当の状態で決める。表示が古いまま向きを決めると逆の命令になって、能力の印で断られた(Python 版 11/19 ユーザー報告: Space の1回目が効かない)。

曲名の取得は遅いアプリがあるので期限が短い(1秒)。間に合わなかったら、直前に読めた曲名を使う。空にすると「曲が変わった」と見誤って、シークを取り消してしまう。

## 5. WinRT の約束を、期限つきで待つ

WinRT の `...Async()` は「あとで結果が届く」約束(`IAsyncOperation`)を返す。段階0.5 の試作は `.join()`(届くまでいつまでも待つ)だった。本番では期限を付ける:

```rust
fn wait<T>(op: &IAsyncOperation<T>, timeout: Duration) -> Result<T, String> {
    loop {
        match op.Status()? {
            AsyncStatus::Completed => return op.GetResults(),
            AsyncStatus::Started => {}
            _ => return Err("failed"),
        }
        if 期限を過ぎた { let _ = op.Cancel(); return Err("timeout"); }
        sleep(5ms);
    }
}
```

5ms ごとに「終わったか」を見る(ポーリング)。終わった知らせを受ける形(`SetCompleted`)にすると、受け取る関数をスレッドをまたいで渡す仕組みが要る。この使い方(1秒に数回)なら、見に行く形で足りる。

`fn wait<T: windows_core::RuntimeType + 'static>` の `<T: ...>` は「いろいろな型の約束に使える関数」(ジェネリクス)。窓口(`Manager`)・曲名(`MediaProperties`)・成否(`bool`)の3種類の約束を、1つの関数で待てる。

## 6. スレッドは1本、仕事は順番に

Python 版は asyncio で「読む繰り返し」と「命令」を同時に進めていた。Rust 版はワーカーのスレッド1本で、順番に行う:

```
loop {
    命令があれば → 実行して結果を知らせ、すぐ読み直す印を付ける
    開いていて、読む時刻か印があれば → 全部読んで知らせる(読めなければ窓口を捨てて空の一覧)
    どちらも無ければ → 次に読む時刻まで(閉じていれば頼みが来るまで)待つ
}
```

待つのは `Condvar`(条件変数)。GUI が頼みごとを積んで `notify_all()` すると、待っているスレッドが起きる。1a-2 の音声のワーカーと同じ道具。

窓口(`SmtcManager`)は一度作ったら使い回し、読めなくなったら捨てて、次の回で作り直す(Explorer の再起動などで、古い窓口が使えなくなることがある)。

## 7. 本物で1回読んでみた(12/06、Claude)

`cargo run --example check_smtc`(読むだけ。Python 版の常駐が動いていても読める):

```
SMTC: 1 件
- Helium.6QDJ...  playing=false  2484.6s / Seconds(2700.341)  seek=true play=true pause=false  「(YouTube の動画の題名)」 (チャンネル名)
```

Helium(YouTube)の SMTC が読めた。ブラウザの行には結び付けない(タブの行で扱う)ので、ペインには出ない。Spotify・mpv などでの再生バーと、再生・シーク(SMTC の書き込み)は 1e-3 の手確認で。

## 8. 確かめたこと

- `cargo test`: 296件(1e-1 から 29件増えた)。
  - Python の `test_1e` から: MatchTest 5件(`test_session_ids` は 1a-2 で `audio.rs` へ移し済み)・ReadSessionTest 5件・CommandTest 9件。`test_1e_r35` から: ReadSessionR35Test 5件・WatcherR35Test 5件。
  - Python 版の WatcherR35Test は、asyncio の繰り返しを手で1回ずつ進めていた。Rust 版は1回ぶん(`poll_once`)を直接呼ぶ。「命令の結果のあとすぐ読む」だけは本物のスレッドで確かめた(読み直しの間隔を 60 秒にしても、すぐ読む)。
- 変異の確認(12/06、Claude): 21通りに壊して、21通りすべてを捕まえた。
