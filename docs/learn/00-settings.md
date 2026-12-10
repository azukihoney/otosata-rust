# 学習ノート 段階0: 設定の読み書き

題材: Python 版 `app/otosata/settings.py`(61行)→ Rust 版 `src/settings.rs`。
Otosata で一番小さく、Windows に触らない部品なので、Rust の基本の形を見るのにちょうどいい。

## 1. プロジェクトの形: pip + venv → Cargo

| Python 版 | Rust 版 | メモ |
|---|---|---|
| `requirements.txt` | `Cargo.toml` の `[dependencies]` | 依存を書く場所 |
| (固定はバージョン指定で) | `Cargo.lock` | 実際に使った版を全部固定する。アプリなので git に入れる |
| `.venv\` | `target\` | ビルドの成果物。git に入れない |
| `python -m unittest` | `cargo test` | テストはビルドと一緒に走る |
| (なし) | `[dev-dependencies]` | **テストのときだけ**使う依存。ここでは一時フォルダを作る `tempfile` |
| (なし) | `cargo clippy` / `cargo fmt` | 公式の注意役と整形役。迷わず毎回通す |

`src/lib.rs`(ライブラリ)と `src/main.rs`(exe)を分けている。判断の部分は lib に置いて、exe はそれを呼ぶだけにする。Python の「`otosata` パッケージ+`otosata.pyw`」と同じ分け方。

## 2. class → struct + impl

```python
class Settings:
    def __init__(self, path=PATH):
        self.path = path
        self.bar_color: str | None = None
        ...
        self.load()
```

```rust
pub struct Settings {
    pub path: PathBuf,
    pub bar_color: Option<String>,
    ...
}

impl Settings {
    pub fn load(path: impl Into<PathBuf>) -> Self { ... }
    pub fn reload(&mut self) { ... }
    pub fn save(&self) -> bool { ... }
}
```

- **データ(struct)と振る舞い(impl)を分けて書く。** Python は class の中に両方。
- **持つ項目は宣言で全部決まる。** Python のように後から `self.xxx = ...` で増やせない。打ち間違いがコンパイルで捕まる。
- **コンストラクタという特別なものは無い。** `Self` を返す普通の関数(`load`)を作るのが慣習。
- `#[derive(Debug, Clone, PartialEq)]` は「表示・複製・比較を自動で作って」という指示。Python の `__repr__`・`__eq__` を自動で生やす感覚。

## 3. メソッドの `self` が3種類ある

| 書き方 | 意味 | ここでの例 |
|---|---|---|
| `&self` | 読むだけ借りる | `save`(書き出すだけで、自分は変えない) |
| `&mut self` | 書き換えるために借りる | `reload`(項目を上書きする) |
| `self` | 自分を渡してしまう(使い切り) | 今回は無し |

Python の `self` はいつでも何でもできる。Rust は**シグネチャを見ただけで「この関数は中身を変えるか」がわかる**。`save` が `&self` なのは、保存しても設定が変わらないことの約束になっている。

## 4. None → Option

```python
self.bar_color: str | None = None
```

```rust
pub bar_color: Option<String>,   // Some("#ff8800".into()) か None
```

Python の型ヒントは飾りで、`None` のまま `.upper()` を呼べば実行時に落ちる。Rust の `Option` は**中身を取り出す操作をしないと使えない**ので、「None かもしれない」を忘れるとコンパイルが通らない。

便利な道具:

- `value.as_str()?` — `?` は「None ならこの関数もすぐ None を返す」。`valid_color` の1行目。
- `ok.then(|| text.to_owned())` — 「真なら Some(…)、偽なら None」。
- `.unwrap_or(true)` — 「None なら true」。Python の `x if isinstance(x, bool) else True` に当たる。

## 5. 型の確かめ方: isinstance → JSON の値を match

Python 版はここで少し苦労している:

```python
def valid_minutes(value) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or not (1 <= value <= 24 * 60):
        return RELEASE_MIN_DEFAULT
    return value
```

`isinstance(value, bool)` を先に見ているのは、**Python では `True` が `int` の仲間**(`isinstance(True, int)` が真)だから。これを忘れると `"release_minutes": true` が 1 分として通ってしまう。

```rust
pub fn valid_minutes(value: &Value) -> i64 {
    match value.as_i64() {
        Some(minutes) if (1..=24 * 60).contains(&minutes) => minutes,
        _ => RELEASE_MIN_DEFAULT,
    }
}
```

Rust(serde_json)では、JSON の真偽値と数は**別の種類**。`as_i64()` は真偽値・小数・文字列には None を返すので、特別扱いが要らない。

- `match` は Python 3.10 の `match` に近いが、**全部の場合を書かないとコンパイルが通らない**(`_` が「それ以外全部」)。
- `Some(minutes) if 条件 =>` のように、形に当てはめながら条件も付けられる(ガード)。
- `1..=1440` は「1 以上 1440 以下」の範囲。`..=` は終わりを含む。`..` だと含まない(Python の `range` と同じ)。

## 6. 例外 → Result と `?`

```python
try:
    with open(self.path, encoding="utf-8") as f:
        data = json.load(f)
except (OSError, ValueError):
    return
```

```rust
let Ok(text) = fs::read_to_string(&self.path) else {
    return;
};
let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&text) else {
    return;
};
```

- Rust には例外が無い。**失敗するかもしれない関数は `Result<成功の値, エラー>` を返す。** 戻り値を見れば失敗しうるかがわかる。
- `let 形 = 式 else { return; };`(let-else)は「形に当てはまらなければ抜ける」。2行目は「読めて、JSON として正しくて、しかもオブジェクト(dict)のときだけ先へ進む」を1行で言っている。Python 版の `if isinstance(data, dict):` もここに入っている。
- 保存側の `try_save` では `?` を使っている。`fs::create_dir_all(dir)?;` は「失敗したらそのエラーを持ってすぐ返る」。Python で例外が上に伝わるのを、**目に見える `?` で書く**感じ。

## 7. 文字列が2種類: `&str` と `String`

- `String` — 自分が持っている文字列(書き換え・保持できる)。struct の項目は `String`。
- `&str` — 誰かの文字列を借りて見ているだけ。関数の引数によく使う。
- `text.to_owned()` / `"...".into()` — 借りたものから自分の `String` を作る。

テストの `s.bar_color.as_deref()` は `Option<String>` を `Option<&str>` に変えて、`Some("#ff8800")` と比べやすくしている。

Python には区別が無い。Rust は「**誰がこのデータの持ち主か**」(所有権)をいつも決めていて、文字列の2種類はその一番身近な例。

## 8. 一時フォルダの寿命: `_dir` と `_` の違い(Rust ならでは)

```rust
let (_dir, path) = setup();
```

`setup()` は一時フォルダ(`TempDir`)とその中のパスを返す。`TempDir` は**変数が消えたときにフォルダを消す**作り(Python の `with tempfile.TemporaryDirectory()` の後始末を、変数の寿命でやる)。

- `_dir` と名前を付けると、関数の終わりまで生きる → テスト中はフォルダが残る。
- `_` だけにすると、**その場で捨てられる** → フォルダがすぐ消えて、テストが変な失敗をする。

Python なら「使わない変数は `_`」で済むところが、Rust では**いつ片付けられるか**が変わる。この「スコープを抜けたら片付く」(RAII)は、あとの段階で Win32 のハンドルや COM 参照を確実に解放するのにも使う。

## 9. テストの置き場所

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() { ... }
}
```

- テストは**同じファイルの下**に書くのが慣習。`#[cfg(test)]` で、普通のビルドには入らない。
- `use super::*;` で、外側(本体)の非公開の関数(`tmp_path`)まで使える。Python なら `_tmp_path` を import するのと同じだが、Rust は「同じファイルの中のテストだから見える」と言語で決まっている。
- `assert_eq!(実際, 期待, "{bad}")` の3つ目は、失敗したときに出す説明。Python の `self.assertEqual(..., msg)`。

## 10. Python 版と少し違うところ

- 色の確かめで、Python 版の正規表現 `^#[0-9a-fA-F]{6}$` は**末尾の改行1つを許してしまう**(`$` が「末尾、または末尾の改行の前」に当たるため)。Rust 版は文字数を7と決めて1文字ずつ見ているので許さない。テスト `valid_color_cases` に書いた。
- 保存した JSON のキーの並びが、Python 版(書いた順)と違って**ABC順**になる。serde_json の既定の入れ物が並べ替える型のため。読み込みには関係しない。
- 置き換え保存は Python の `os.replace` → Rust の `fs::rename`。Windows ではどちらも「あれば上書き」で置き換える。

## 確かめたこと

- `cargo test`: Python の `SettingsTest` 10件を移して全部成功。
- わざと壊して捕まるか: 分の下限・上限・色の桁数・16進の判定・`keep_played` の既定・一時ファイルの後始末の6か所を壊して、6か所とも失敗になった。何も変えない対照は成功のまま。
- `cargo clippy`・`cargo fmt --check` も通った。
