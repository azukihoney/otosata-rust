# Otosata (Rust / Win32)

アプリごと・ブラウザのタブごとの音量を、画面の左端から出るペインで操作する Windows 用の常駐ツール。Python (PySide6) で作った Otosata を、Rust と Win32 の直書きへ移したもの。

## できること

- アプリごとの音量・ミュート・メーター、Windows 全体の音量、出力先の切り替え
- ソロ(選んだアプリ・タブ以外を黙らせ、解くと元に戻す)
- 再生バー(SMTC 経由の再生・一時停止・シーク)
- `Ctrl+Shift+1`、トレイ、タスクバーの上でのホイールでペインを開く
- ブラウザ拡張と WebSocket(`127.0.0.1:47613`)でつなぎ、タブごとの音量・ミュート・再生を操作する

## 動かす

Windows 用(確かめたのは Windows 11)。ビルドには Rust(edition 2024)と、Windows SDK の `rc.exe`(exe にアイコンとマニフェストを入れるのに使う)が要る。

```
cargo build --release
target\release\otosata.exe            # 常駐する
target\release\otosata.exe --toggle   # ペインの開閉
target\release\otosata.exe --quit     # 常駐を終える
```

設定は exe と同じフォルダの `data\settings.json` に書かれる。

## 注意

- タブの行に使うブラウザ拡張と、仕様書(`SPEC.md`)は、このリポジトリには入っていない(Python 版のリポジトリにあり、公開していない)。拡張が無くても、アプリの行・ソロ・再生バーは動く。
- `AGENTS.md`・`docs/` は作ったときの記録(段階ごとの手確認・学習ノート)。手確認の記録にある `PC-A`・`PC-B` は、確かめた機械の呼び分け。
- 実装の大部分は AI(Claude)が書き、作者が段階ごとに実機で確かめた。

## ライセンス

[MIT](LICENSE)
