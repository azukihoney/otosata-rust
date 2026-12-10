# 学習ノート 段階2e: ソロ中のタブの M(タブ単位の例外)

題材: `src/pane/tab_solo.rs`(ペインの例外の段階)、`src/audio_worker.rs`(`Op::TabMute`・`Op::TabReady`)、`src/pane/tabs.rs`(`TabOp::SoloStart`・`SoloRestore`、つながり・タブの一覧の変化を段階へ渡す)、`src/win/pane_window.rs`(拡張へ送る・返事を振り分ける)、テストは `src/audio_worker/tests/tab_solo.rs` と `tests/reborn.rs` の後半。
Python 版の `pane.py` の `_unmute_quiet_browser_for_tab`・`start_tab_solo`・`stop_tab_solo`・`_restore_tab_mutes`・`on_tab_solo_invalidated` と、`audio_worker.py` の `tab-mute`・`tab-ready` にあたる。

## 1. 何をしたいのか

ソロ中(たとえば mpv だけを鳴らしている)に、黙っているブラウザの中の **1つのタブだけ** を聞きたい(11/19 ユーザー報告)。ブラウザのミュートは Windows ではブラウザ全体に効くので、ただ外すと全部のタブが鳴ってしまう。そこで、拡張とワーカーで順番を決めて動く:

```
始める:  拡張「ほかのタブを黙らせて」(soloTabStart) → 返事 → ワーカー「ブラウザのミュートを外して」(TabMute false)
止める:  ワーカー「ブラウザを黙らせ直して」(TabMute true) → 拡張「タブのミュートを戻して」(soloTabRestore)
         → 返事 → ワーカー「戻し終えた」(TabReady)
```

始めるときは「先にタブ、後でブラウザ」、止めるときは逆の「先にブラウザ、後でタブ」。どちらも、途中で止まったときに **全部のタブが鳴る瞬間** を作らないための順番。

## 2. 段階を enum にする

Python 版は段階を文字列で持っていた(`""`・`"preparing"`・`"active"`・`"restoring"`・`"restore_pending"`)。Rust では enum にした:

```rust
pub enum TabSoloPhase { Idle, Preparing, Active, Restoring, RestorePending }
```

文字列だと書き間違い(`"restore-pending"` など)が実行するまで分からないが、enum ならコンパイラが止める。さらに `match` で全部の段階を書かないとコンパイルが通らないので、段階を足したときに直し忘れた所が全部見つかる(`stop_tab_solo` の `match self.tab_solo.phase { … }`)。

## 3. 「止めたあとに続けること」を、関数ではなく値で持つ

Python 版は、止めたあとに続けることを **関数そのもの** で覚えていた:

```python
self.stop_tab_solo(lambda: self._on_device(key))
```

Rust でも閉包(`Box<dyn FnOnce(&mut Pane)>`)で持てるが、その閉包が `self` を借りたまま覚えられると、借用の決まりとぶつかる。そこで、続けることの **種類** を値で持つ:

```rust
pub enum Next { Solo(String), Unsolo, Device(String), UnmuteForTab(String), Quit }
```

止め終えたら `run_tab_solo_next` が `match` で振り分けて実行する。値なので、ログに出せる・テストで比べられる・「失敗したら捨てる」(`self.tab_solo.next = None`)が分かりやすい、という良さもある。

## 4. 番号で返事を振り分ける

拡張の返事もワーカーの結果も、あとから番号つきで届く。Python 版は番号 → 関数(`self._bridge_callbacks[cid] = prepared`)で覚えていた。Rust 版は:

- 拡張の命令: `start_id`・`restore_id` に番号を覚え、届いた番号と比べて `on_prepared`・`on_restored` を呼ぶ(`tab_solo_result`)。
- ワーカーの頼み: 番号 → 種類(`Purpose::Unmute`・`Remute`)の表に覚え、`command_result` の頭で先に拾う(`tab_solo_audio_result`)。期限を過ぎた(`Pending`)は取り消しではないので、表から消さずに待ち続ける。

ペインは拡張にもワーカーにも直接は触らない。積んでおいて(`tabs.out`・`audio_out`)、窓の側が送る。1c-2 のタブの命令と同じ形にそろえた。

## 5. 2c・2d とのつながり

- ワーカーは、拡張がタブを戻し終えるまで、そのブラウザへの自動の書き込みを止める(`tab_guard`)。戻す途中で引継ぎが勝手にブラウザのミュートを外すと、全部のタブが鳴るため。`TabReady` で外す。古い世代の `TabReady` では外さない。
- 例外で外したブラウザ(`tab_unmuted`)は、外の解除(ほかのミキサーで外した)と取り違えない(2c の `reconcile`・`restore_one` で使う)。
- ソロ中に出力先が替わったら(2d)、新しい出力先のブラウザは黙らせていないので、黙らせ直しをせずにタブの戻しへ進み、戻せたらソロを解く(11/21 査読 R1)。一度失敗しても、つなぎ直して戻せたら解く(11/24 査読 F2)。
- 拡張とつながっただけ(hello の前)では戻しを送らない。版が一致してから送る(11/20 PC-A の C1)。

## 6. Python のテストを「本物の順番」で移す

SoloTabMuteTest は、Python 版では同期の偽物(ペインが自分でブラウザのミュートを外す、古い道)で書かれていた。Rust 版のペインは拡張とワーカーの道しか持たないので、同じ場面を本物の順番で確かめた。そのため、期待が Python 版と違うものが2つある(どちらも Python 版の本番の道と同じ):

- ミュートしていたタブの M: Python 版の古い道は「タブのミュートも直接外す」だった。本番の道では、拡張の `soloTabStart` がそのタブを鳴らす。ペインはそのタブへ例外の命令を送る。
- 同じタブの2回目の M: 古い道は「2回目はタブのミュート」だった。本番の道では「例外を止める」(ブラウザを黙らせ直して、タブを戻す)。

偽の拡張(`X`)は、ペインが積んだ命令を覚えて番号を返し、返事はテストが好きな時に返す。返事の順番・失敗・遅れを、テストが自由に作れる。

## 7. 移したテストと、変異の確認

| Python | Rust |
|---|---|
| `test_2_master_solo` の SoloTabMuteTest(7) | `solo_tab_*`(`tests/tab_solo.rs`) |
| `test_audio_worker` の PaneAsyncTest のタブのソロ(3) | `pane_async_tab_solo_*`・`pane_async_second_tab_m_*` |
| `test_reconnect_order` のうち終了に関係しない7件 | `reconnect_*`(`test_real_bridge_hello_…` は、本物の通信の hello の扱いが 1c-1 の `test_bridge` で確かめ済みなので、ペインの順番の分を `reconnect_restore_waits_for_matching_hello` などで確かめた) |
| `test_solo_endpoint` のタブの例外の3件・BrowserFamilyEndpointTest の2件 | `solo_endpoint_*`(`tests/tab_solo.rs`) |
| `test_solo_reborn` のタブの例外の7件・`test_endpoint_token_reuse` の `test_tab_guard_delays_inherited_restore` | `reborn_tab_*` など(`tests/reborn.rs`)・`token_reuse_tab_guard_delays_inherited_restore` |

後で移すもの(段階2f): 終了の前にタブを戻す(`ControllerAsyncTest`・`test_reconnect_order` の終了の2件)。

テストは計520件(486 → 520)。変異25件をすべて検出(4件はテストを足してから)。変異で見つかった穴の例:

- 「戻し終えた」(`TabReady`)を送らなくても、全部のテストが通った。テストのブラウザが弱い key(`helium`)で、戻しの予定が作られず、守り(`tab_guard`)の効く道を通らなかったため。本物の形(exe のフルパス・系統つき)のブラウザで、ふつうに止めてからソロを解くテストを足した。
- 変異そのものの書き方の失敗もあった: `Option::is_none_or(|_| false)` は、None のときは true を返す。「所有記録が無い」場合は変異の後も断ってしまい、「前の世代の所有記録」の判定だけを外していた。どこを外したのかを確かめてから、その半分を確かめるテストを足した。
