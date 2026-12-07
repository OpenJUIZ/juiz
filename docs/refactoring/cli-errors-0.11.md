# 0.11.0 の juiz コマンドのエラーの出し方

juiz 本体のリファクタリング(issue #742)の Step 9(#752)で、`juiz` コマンドがエラーのときの出し方を変えました。リリースノートに書く内容です。

## 変わったこと

| | 0.10 まで | 0.11.0 から |
|---|---|---|
| 終了コード | System を立てるサブコマンド(下の表)の多くは、エラーでも **0** | **1** |
| エラーの出る先 | 標準出力 | **標準エラー** |
| エラーの形 | `Error: <エラーの Debug 表示>`(`Caused by:` と番号付きの行が続く) | `error: <エラー>: <原因>: …`(原因までを `: ` でつないだ 1 行) |

対象のサブコマンド(System を立てるもの):

- `juiz process list | info | call | call-partial`
- `juiz container list | info | destroy | pose | pose-state | model | set-model`
- `juiz container-process list | info | call | call-partial`
- `juiz ec list | start | stop`
- `juiz connection create | delete | list`
- `juiz composite create | list | info | destroy`
- `juiz transform …`・`juiz anchor …`・`juiz type …`
- `juiz idl export-ros2 --from-system`・`juiz idl import-ros2 --from-system`
- サブコマンドなしの `juiz -f <conf>`(conf が読めない・プラグインが無いなど。終了コードはもとから 1、出る先が標準エラーに)
- `juiz setup home | cleanhome`(ホームディレクトリが分からないとき。以前は表示して終了コード 0。デバッグ用の `cleanhome` の表示もやめた)
- `juiz model check`(終了コードはもとから 1、出る先が標準エラーに)

`juiz name`・`juiz broker`・`juiz sdk`・`juiz import`・`juiz pack`・`juiz run`・`juiz install` などは、もとから標準エラーと終了コード 1 でした。

成功したときの標準出力は変えていません。`juiz composite create` は途中で失敗しても、それまでに作ったものを `created: …` で標準出力に出してから、エラーを標準エラーに出します。

## 影響

- シェルのスクリプトで `juiz process call …` などの終了コードを見ている場合は、エラーで止まるようになります(`set -e` なども)。
- 標準出力に `Error` が含まれるかでエラーを見分けていた場合は、終了コードか標準エラーを見てください。
- サイトのガイド(container-model の起動時のエラーの例など)は 0.11.0 の公開に合わせて直します。
