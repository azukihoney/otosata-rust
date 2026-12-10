# 学習ノート 段階1e-1: 開いたときの並びと、アプリの窓を前に出す

題材: `src/pane.rs`(並べ方・組の開閉・Enter)、`src/pane/tabs.rs`(畳んだ組の中のタブ)、`src/pane_view.rs`(見出しの行)、`src/win/foreground.rs`(窓を前に出す)、`src/win/pane_window.rs`・`src/win/resident.rs`(結果の受け取り・設定に覚える)、`src/pane/tabs/tests/order.rs`(Python の `test_1e` の並びと窓の分)。
Python 版の `pane.py` の `_partition`・`GroupRow`・`toggle_group`・`_bring_to_front` と、`winapi.py` の `bring_exe_to_front` にあたる。

## 1. 段階1e を3つに分けた(12/06)

| | 中身 | 移すテスト |
|---|---|---|
| 1e-1 | 開いたときの並び・組の開閉・アプリの窓を前に出す(このノート) | `test_1e` の GroupTest・BrowserGroupTest・FrontTest・PinnedTabVolumeTest、`test_1e_r35` の SeekR35Test、`test_pin` の残りの後半 |
| 1e-2 | SMTC の読み取り・照合・命令 | `test_1e` の MatchTest・ReadSessionTest・CommandTest、`test_1e_r35` の ReadSessionR35Test・WatcherR35Test |
| 1e-3 | ペインに SMTC の再生バー、手確認(SMTC の書き込みも) | `test_1e` の MediaTest |

## 2. 並び: 鳴っている → 畳んだ組 → システム音

```
Helium                         ← 鳴っている(名前順)
Spotify
▸ 音声プロセス(無音/停止) (2)   ← 見出しの行。Enter・クリックで開く(▾)
  Zoom                          ← 組の中(畳むと隠れる)
  Game
システム音                      ← 一番下
```

1a〜1d では、この組を作らずに「鳴っていない行」も全部見せていた(1a のテストの並びの期待値から、見出しを除いていた)。1e-1 で Python 版と同じ並びにして、1a のテストも Python 版の `test_pane` と同じ期待値(`group:silent` を含む)に直した。

- タブの行があるブラウザは、音声セッションが止まっていても上に置く(タブを畳みの中に隠さない)。
- 開いている間は並べ替えない。組の中の行が鳴り始めたら、場所はそのままで「再生中」の印を付ける。メーターは組の中でも動く。閉じて開き直すと、鳴っている組へ移る。
- 組を開いた/畳んだ状態は、設定(`group_open`)に覚えて、次に開くときもその状態で始める(11/19 ユーザー指示)。

## 3. 見出しも「行」の1つにした

見出しの行は、`PaneRow` に `is_group: true` を付けたもの。組の中の行には `silent: true` を付ける。

```rust
pub fn is_hidden(&self, index: usize) -> bool {
    self.rows.get(index).is_some_and(|r| {
        (r.is_tab() && self.collapsed()) || (r.silent && !self.group_open)
    })
}
```

1c-2 で「畳んだタブの行」を見えていない扱いにした仕組み(`is_hidden`)に、条件を1つ足しただけで、↑↓・レイアウト・スクロールが全部、畳んだ組の行を飛ばすようになった。同じ所に判定を集めておいた効き目。

見出しの行は「音量を動かせない」(`volume_usable` が false)ので、←→・ホイール・つまみは何もしない。ミュートも頼まない(`toggle_mute` で断る)。印・メーターも出さない。

## 4. Enter の振り分け

```rust
fn enter(&mut self, index: usize, now: Instant) -> Vec<Effect> {
    if row.is_group { return self.toggle_group(); }          // 見出し: 開閉
    if row.is_tab() { return self.activate_tab(index, now); } // タブ: タブへ移動(1c-2)
    if row.gone || row.is_system || 仮の親 { return Vec::new(); }
    vec![Effect::Front(index)]                                // アプリ: 窓を前に出す
}
```

窓を前に出すのは Win32 の仕事なので、状態機械は `Effect::Front(行)` を返すだけ。窓の側(`pane_window::bring_to_front`)が、その行の exe の一番前の窓を探して前に出し、結果を `front_result` で返す。出せたら閉じる(📍固定中は閉じない)、出せなければ「前に出せる窓が見つかりません」。

`EnumWindows` は前にある窓から順に呼んでくれる(Z 順)ので、その exe の最初の窓が一番前。最小化していたら元に戻してから前に出す。ペインはホットキーで前面にいるので、前面を譲る権利を持っている(1c-2 の「タブへ移動」と同じ理由)。

## 5. 組を開いた/畳んだことを、設定に書くまで

状態機械は「開いた/畳んだ」を覚えておくだけ(`group_toggled`)。窓の側が `run_effects` のたびに取り出して、常駐(`resident`)の設定に書く。

```rust
if let Some(open) = with_ui(|u| u.pane.take_group_toggled()).flatten() {
    super::resident::remember_group_open(open);
}
```

`pane_window` から `resident` を呼び、`resident` からも `pane_window` を呼んでいる(お互いを呼ぶ)。Rust のモジュールは、お互いを使い合ってもよい(Python の import のような順番の問題が無い)。借用だけは、それぞれの `with_state` / `with_ui` の中で閉じている。

## 6. 確かめたこと

- `cargo test`: 267件(1d から 19件増えた)。
  - Python の `test_1e` から: GroupTest 9件・BrowserGroupTest 2件・FrontTest 3件・PinnedTabVolumeTest 1件。`test_1e_r35` の SeekR35Test 3件(タブのシークのまとめ方。Python 版は QTimer を手で止めて流していた。Rust 版は時計を 299ms・300ms と進めて確かめる)。`test_pin` の `pinned_stays_after_tab_activate_and_front` の後半(アプリの窓を前に出しても、固定中は閉じない)。
  - 1a のテスト7件の期待値を、Python 版と同じく組の見出しを含む並びに直した。`pane_view` のテストの準備は、組を開いた状態にした(全部の行を見るため)。
  - 新しく書いた確かめ: 見出しの行は低い(`group_header_is_a_short_row`)。
- 変異の確認(12/06、Claude): 19通りに壊した。はじめに試せた17通りのうち13通りを捕まえた(2通りは書き間違いで試せていなかった)。
  - 素通りした4通りのうち3通りは、テストを足して捕まえた: 見出しの行でミュート・音量を頼んでしまう(2通り。テスト用の窓口が頼まれた行を覚えるようにして、何も頼んでいないことを確かめた。Python 版は「音量が変わっていない」だけを見ていた)、見出しの行がアプリの行と同じ高さになる(高さのテストを足した)。
  - 試せていなかった2通り(組の中の行が隠れない・矢印が状態に付いてこない)は、試し直してどちらも捕まえた。
  - 残りの1通り(取り直しで見出しの行を「消えた」にする)は、動きの変わらない変異。見出しは印も操作も持たないので、見え方が変わらない。
- 画面に出さずに描いた画像(`examples/render_pane.rs` の1枚目): Helium・Spotify、「▸ 音声プロセス(無音/停止) (2)」、システム音の並びを見た。
- 手確認は 1e-3 でまとめて行う(組の開閉・覚えておく・アプリの窓を前に出す)。
