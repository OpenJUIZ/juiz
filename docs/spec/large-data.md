# 大きなデータの受け渡し(生バイトのフレームと共有メモリ)仕様

- 状態: 確定(大きなデータ Step 2、issue #232、2026-10-28)
- 親 issue: #229。計画と経緯はプロジェクトの計画書 ipc-broker-review.md(2026-10-28 確定)にある。基準の数字は #230 のベンチ(`juiz_core/tests/integration/bench/image_transfer.rs`)
- 関連: IPC ブローカーの仕様 [ipc-broker.md](ipc-broker.md)、データ型の仕様 [datatype.md](datatype.md) §3.3・§4、遅延評価の仕様 [lazy-evaluation.md](lazy-evaluation.md)
- この文書は #233(IPC の作り直しと A)、#234(qmp に A)、#235(共有メモリ B)、#236(pyjuiz の IPC クライアント)の実装の基準になる。実装で仕様を変えるときは、同じ PR でこの文書を直す
- 「しなければならない」「エラーにする」は必須の規則、「してよい」は任意を表す
- (#662 で変更)qmp の実装は juiz から [OpenJUIZ/juiz_qmp_broker](https://github.com/OpenJUIZ/juiz_qmp_broker) に移った(#661)。§4 の qmp の決めごと(フレームの送り方)はそのまま。使うときは `juiz broker install qmp` で入れる。juiz_core の `bench::image_transfer` から qmp の段は外し、qmp のベンチは juiz_qmp_broker の `bench::image_transfer` にある(broker-plugin-abi.md §15)

## 1. 目的と用語

同じマシンの別プロセス(と、qmp で別マシン)へ、カメラ画像などの大きなデータを速く渡す。標準は 1280x720(720p)の RGB 画像、最大は 3840x2160(4K)を想定する。

| 用語 | 意味 |
|---|---|
| フレーム | 1 回の要求または応答を表すバイト列。JSON のヘッダと、0 個以上の本体からなる(§3) |
| ヘッダ | フレームの先頭にある JSON。関数名や識別子、小さな値を入れる |
| 本体 | ヘッダの外に生バイトのまま置く大きな値。画像の画素や数値の配列 |
| A | 本体を生バイトのままフレームに入れて送る方式(§3) |
| B | 本体を共有メモリのリングに書き、フレームには場所だけを入れて送る方式(§6) |
| C | 受け手が共有メモリを指したまま値を使い、コピーもしない方式。この文書では扱わない(§9) |
| リング | B で送り手が持つ共有メモリの領域。決まった数の枠を順に上書きして使う |
| 枠 | リングの中の 1 フレーム分の場所 |

### 1.1 基準の数字(#230、クラウドの Xeon 4 コア、release、1 回あたり ms)

| | 生 / PNG [MB] | HTTP の call の戻り値 | うち PNG 圧縮 | うち PNG 展開 | 生バイトを Unix ソケットで | 同じプロセス内の call |
|---|---|---|---|---|---|---|
| 720p | 2.76 / 1.84 | 24.1 | 10.9 | 8.0 | 0.63 | 0.23 |
| 1080p | 6.22 / 4.13 | 52.5 | 25.7 | 18.6 | 1.6 | 0.59 |
| 4K | 24.88 / 16.51 | 195.3 | 96.2 | 79.0 | 15.7 | 4.3 |

HTTP の時間の約 8 割が PNG の圧縮と展開なので、A で PNG をやめれば 720p・1080p は数 ms に収まる。4K は生バイトでも 16ms かかる(25MB を毎回新しく確保するページフォールトを含む)ので、B で受け持つ。

## 2. 基本方針

1. **A で 720p・1080p をまかなう。** IPC ブローカー(#233)と qmp ブローカー(#234)は同じフレーム形式(§3)を使う。画像は PNG にせず、画素をそのまま送る。
2. **B で 4K を受け持つ。** 同じマシンの IPC だけで使う。まず Topic の push に入れる(§6)。Topic ごとに conf で枠を設定する。受け手が遅いときは古いフレームを捨てる。
3. **HTTP は PNG のまま。** ブラウザや curl から使えることを優先する。ただし今の不具合(§7)は直す。
4. **カプセルの種類は増やさない。** 受け手は今と同じ `Capsule::Value` / `Capsule::Image` を作る。受け手側のコピーは 1 回残る(なくすのは C)。
5. **値の意味は変えない。** フレームで送っても、HTTP や同じプロセス内で渡したときと同じ値が受け手に届かなければならない(数値の整数と小数の区別、画像の画素形式を含む)。

## 3. フレーム形式(A)

### 3.1 バイト列

数はすべてリトルエンディアン。

```text
+--------+-------------+---------------------+-----------+---------+-----------+---------+---
| "JZF1" | header_len  | header (UTF-8 JSON) | body_len0 | body0   | body_len1 | body1   | ...
| 4 byte | u32         | header_len byte     | u64       | ...     | u64       | ...     |
+--------+-------------+---------------------+-----------+---------+-----------+---------+---
```

- 先頭の 4 バイト `JZF1` は形式とその版を表す。違う値が来たら、受け手はエラーにして接続を閉じなければならない(続きの区切りがわからないので、エラー応答は返さない)。
- 本体の数は、ヘッダの `bodies` の要素の数(§3.2)。本体はその順に並ぶ。
- 本体の位置合わせ(パディング)はしない。
- 本体が共有メモリにあるとき(B、§6.4)、その本体の `body_len` は 0 で、バイトは続かない。

### 3.2 ヘッダ

要求:

```json
{
  "id": 17,
  "kind": "request",
  "param": {
    "method_name": "update",
    "class_name": "process",
    "function_name": "call",
    "identifier": "ipc://cam0/process/capture0::capture"
  },
  "map": {
    "image": {"body": 0},
    "gain": {"value": 1.5}
  },
  "bodies": [
    {"kind": "image", "width": 1280, "height": 720, "format": "rgb8", "stride": 3840}
  ]
}
```

応答:

```json
{
  "id": 17,
  "kind": "response",
  "result": {"body": 0},
  "bodies": [
    {"kind": "image", "width": 1280, "height": 720, "format": "rgb8", "stride": 3840}
  ]
}
```

エラー応答:

```json
{
  "id": 17,
  "kind": "error",
  "error": {"class_name": "process", "function_name": "call", "message": "..."}
}
```

| キー | 意味 |
|---|---|
| `id` | 要求ごとに送り手が付ける通し番号(u64)。応答は同じ `id` を返さなければならない。受け手は合わなければエラーにして接続を閉じる |
| `kind` | `request` / `response` / `error` |
| `param` | 今の `CapsuleMap` の `__param__` と同じもの。`method_name`(`create` / `read` / `update` / `delete`、小文字)・`class_name`・`function_name` を必ず含む。値はすべて文字列 |
| `map` | 今の `CapsuleMap` の `__map__` にあたる。キーは引数名、値はカプセルの表し方(§3.3) |
| `result` | 応答のカプセル(§3.3) |
| `option` | 応答のカプセルのオプション(`CapsulePtr::set_option` で付けたもの)。無ければ省いてよい。要求の経路(`class_name`・`function_name` など)は入れない。結果は HTTP で受け取ったものと同じにする(#277) |
| `bodies` | 本体の説明の配列(§3.4)。本体が無ければ省いてよい |
| `error` | エラーの内容。受け手の BrokerProxy は `JuizError::BrokerProxyRemoteError { class_name, function_name, message }` にする(#231 と同じ) |
| `trace` | (#710 で追加)要求だけに付ける、省略できるトレースの文脈 `{"traceparent": "...", "tracestate": "..."}`。W3C Trace Context の文字列。読み方・書き方・古い juiz との混在は telemetry.md §7.3・§7.4。無ければ省く |

`param` と `map` を今の形に合わせるのは、受け手の `CRUDBroker` の処理(`on_value_request` と同じ振り分け)をそのまま使うため。受け手は `Value` を経由せずに `CapsuleMap` を組み立て、画像のカプセルを直接入れなければならない。

### 3.3 カプセルの表し方

| 形 | 意味 |
|---|---|
| `{"value": <JSON>}` | `Capsule::Value`。値は datatype.md §4 の辞書の表し方(`bytes` は base64 の文字列) |
| `{"empty": true}` | `Capsule::Empty` |
| `{"body": <番号>}` | `bodies` の何番目の本体か。画像か数値の配列(§3.4) |

- `Capsule::Native` は送る前に encode し(lazy-evaluation.md §2)、結果の Value / Image として送る。
- 本体を参照できるのは `map` の値と `result` だけ。Value の中の一部(辞書のフィールドや配列の要素)を本体に出すことはしない(§9)。

### 3.4 本体の種類

#### 画像 `image`

`Capsule::Image`(`DynamicImage`)を送る。PNG などに圧縮しない。

```json
{"kind": "image", "width": 1280, "height": 720, "format": "rgb8", "stride": 3840}
```

| `format` | `DynamicImage` | 1 画素のバイト数 | 1 チャンネルの型 |
|---|---|---|---|
| `l8` | `ImageLuma8` | 1 | u8 |
| `la8` | `ImageLumaA8` | 2 | u8 |
| `rgb8` | `ImageRgb8` | 3 | u8 |
| `rgba8` | `ImageRgba8` | 4 | u8 |
| `l16` | `ImageLuma16` | 2 | u16(リトルエンディアン) |
| `la16` | `ImageLumaA16` | 4 | u16 |
| `rgb16` | `ImageRgb16` | 6 | u16 |
| `rgba16` | `ImageRgba16` | 8 | u16 |
| `rgb32f` | `ImageRgb32F` | 12 | f32(リトルエンディアン) |
| `rgba32f` | `ImageRgba32F` | 16 | f32 |

- `stride` は 1 行のバイト数。`width × 1 画素のバイト数` 以上でなければならない。本体の長さは `stride × height` でなければならない。合わなければエラーにする。
- Rust の送り手は `DynamicImage::as_bytes()` をそのまま書き、`stride` は `width × 1 画素のバイト数` にする(余白なし)。余白のある `stride` は、行の終わりに余白を持つ画像(C++ の `cv::Mat` など)の送り手のためにある。受け手は余白を取り除いて `DynamicImage` を作る。
- 上の表にない形式(BGR など)はフレームでは送らない。`bgr8` は足さず、C++ / Haskell のプラグインが BGR で返した画像は libjuiz_sdk が RGB に並べ替えてから `Capsule::Image` に入れる(§10、#253 で決めた)。

#### 数値の配列 `array`

Value がまるごと数の配列で、要素が多いとき、JSON の数値の列ではなく生バイトで送る。点群などを想定する。

```json
{"kind": "array", "dtype": "f64le", "count": 300000}
```

| `dtype` | 要素の条件 | 1 要素のバイト数 |
|---|---|---|
| `i64le` | すべて i64 で表せる整数(serde_json の `as_i64()` が値を返す) | 8 |
| `f64le` | すべて小数(serde_json の `is_f64()` が真) | 8 |

- 送り手は、`map` の値か `result` が配列で、要素の数が 1024 以上で、上のどちらかの条件を満たすとき、本体に出してよい。整数と小数が混ざっている配列は本体に出さない(整数を小数にすると値の意味が変わるため、§2 の 5)。
- 受け手は `Value::Array` を作り、`i64le` の要素は整数、`f64le` の要素は小数にしなければならない。受け手は必ず両方を受け付けなければならない。
- 本体の長さは `count × 8` でなければならない。

#### `bytes` を本体にしない理由

datatype.md の `bytes` は Value の中では base64 の文字列なので、送り手はほかの文字列と見分けられない。`bytes` を生バイトで送るのは、バイト列のカプセルができたとき(C か、その後)に検討する(§9)。

### 3.5 上限と不正なフレーム

| 項目 | 既定値 | 超えたとき |
|---|---|---|
| `header_len` | 64 MiB | エラー応答を返して接続を閉じる(残りを読み飛ばさない) |
| 1 フレームの合計(ヘッダ + 本体) | 1 GiB | 本体の長さはわかっているので読み飛ばし、エラー応答を返す。接続は保つ |

- 合計の上限は、ブローカーの manifest の `max_frame_bytes` で変えてよい。4K の `rgba32f`(約 133 MB)も既定で通る。
- ヘッダの JSON が読めない、必須のキーが無い、本体の数や長さが説明と合わないときは、エラー応答を返す。区切りが保てていれば接続は保つ。

### 3.6 書き方と読み方

- 送り手は本体を別のバッファに複製せず、ヘッダと本体をまとめて書く(`write_vectored` など)。画像は `as_bytes()` の参照をそのまま書く。
- 受け手は本体を、最終的な `DynamicImage` / `Vec` の領域へ直接読み込む(`read_exact`)。中間のバッファに読んでから複製しない。
- これで送り手と受け手のコピーは、カーネルとの間の 1 回ずつになる。

## 4. 通り道ごとの扱い

| 通り道 | 形式 | 担当 |
|---|---|---|
| IPC | §3 のフレームで要求と応答を送る。接続は使い回す(ipc-broker.md §5) | #233 |
| qmp | 要求ごとの双方向ストリームに、要求のフレームを 1 つ書いて閉じ、応答のフレームを 1 つ読む。今の MessagePack と `__qmp_error__` はやめる | #234 |
| HTTP | 今のまま(画像は PNG、multipart)。§7 の不具合は直す | #233 |
| 同じプロセス内 | 今のまま(カプセルを直接渡す) | — |
| 同じプロセス内の Rust のプラグイン(C ABI) | §3 のヘッダと本体を、先頭の 4 バイトと長さなしでポインタで渡す。共有メモリは使わない(rust-plugin-abi.md §5)。フレームの読み書きは juiz_sdk に移す | #329〜#331 |

- qmp の新旧は互換でない。古い qmp と新しい qmp をつなぐと、先頭の 4 バイトが合わずにエラーになる。リリースノートに書く(#237)。
- ヘッダは qmp でも JSON にする。小さなヘッダでは JSON と MessagePack の差は無視でき、他の言語のクライアントを書きやすい。

#234 の qmp の実装で決めたこと:

- 要求ごとに双方向ストリームを 1 本開き、要求のフレームを書いて送信側を閉じる。サーバーは応答(またはエラー応答)のフレームを 1 つ書いて閉じる。ストリームの中で失敗しても、そのストリームを捨てるだけで QUIC の接続は保つ。
- フレームの読み書きは IPC と同じ `juiz_core::frame`。QUIC のストリームを同期の `Read` / `Write` に見せる小さな包みを使い、本体は最終的な領域へ直接読む。
- 上限は IPC と同じく、ブローカーとブローカープロキシの manifest の `max_frame_bytes`(既定 1 GiB)。以前の qmp の 64 MiB の上限はやめた。
- 速さ(#230 のベンチ、同じマシンのループバック): 720p の call の戻り値で約 11〜13ms、HTTP の約 2 倍速いが IPC の 5〜6 倍遅い。QUIC そのもの(quinn だけで 2.76 MB を送る)でも約 11ms で、1.4 KB ほどの UDP パケットごとの暗号化と送受信が効いている。同じマシンなら IPC を使う。別マシンでは回線の速さ(1 Gbps で 720p は約 22ms)の方が効く。

## 5. Topic で Value 以外を通す

- Topic は `Capsule::Value` だけでなく `Capsule::Image` と `Capsule::Native` も通さなければならない。`Capsule::Empty` はエラーにする。
- Topic は受け取った `CapsulePtr` をそのまま(中身を複製せずに)転送先のブローカーと購読者に渡す。今の `capsule_ptr_to_capsule` のような値の複製はしない。
- ブローカー越しの push は、各ブローカーの形式で送る(IPC・qmp はフレーム、HTTP は PNG の multipart)。

## 6. 共有メモリ(B)

### 6.1 使う条件と conf

B は次のすべてを満たす push で使う。

1. Topic の push である(call の引数と戻り値には使わない。§9)。
2. 転送先のブローカーが IPC である(同じマシン)。
3. その Topic の conf に `shared_memory` がある。
4. 本体の長さが `min_bytes` 以上である。

満たさない push は A で送る。

conf にはトップレベルの `topics:` を足し、Topic ごとに書く。

```yaml
topics:
  - name: camera/image          # Topic の名前。ネームスペースの解決は Topic の名前と同じ (#149)
    shared_memory:
      slots: 4                  # 枠の数。既定 4、2 以上
      slot_bytes: 33554432      # 1 枠のバイト数。既定は auto (§6.7)
      min_bytes: 1048576        # これより小さい本体は A で送る。既定 1 MiB
```

- 設定は送り手(その Topic に publish する Process がある juiz)の conf に書く。受け手の conf は見ない。
- `topics:` に書いた名前の Topic がまだ無くても、Topic ができたときに設定を当てる。
- `shared_memory: {}` と書けば既定値で使う。

### 6.2 領域の配置

リングは送り手の juiz が Topic ごとに 1 つ持つ。購読者が複数いても、書き込みは 1 回で済む。

```text
offset 0                    : 領域ヘッダ (4096 byte)
offset 4096                 : 枠ヘッダ × slots (各 64 byte)
offset data_offset          : 枠 0 のデータ (slot_bytes)
offset data_offset + slot_bytes : 枠 1 のデータ
...
```

| 領域ヘッダ | 位置 | 型 | 意味 |
|---|---|---|---|
| magic | 0 | `"JZSM"` | 形式 |
| version | 4 | u32 | 1 |
| slots | 8 | u32 | 枠の数 |
| (空き) | 12 | 4 byte | 0 |
| slot_bytes | 16 | u64 | 1 枠のバイト数。4096 の倍数 |
| data_offset | 24 | u64 | 枠 0 のデータの位置。4096 の倍数(`4096 + 64 × slots` を 4096 の倍数に切り上げた値) |
| region_id | 32 | 16 byte | 領域の UUID(バイト列) |

| 枠ヘッダ | 位置 | 型 | 意味 |
|---|---|---|---|
| seq | 0 | `AtomicU64` | 書き込みの状態(§6.3) |
| len | 8 | u64 | 書いたバイト数 |

数はすべてリトルエンディアン(この領域は同じマシンの中だけで使う)。

### 6.3 書き込み

送り手は push ごとに通し番号 `n`(1 から)を進め、枠 `n % slots` に書く。枠ヘッダの `seq` で、書き込み中と書き終わりを区別する(シーケンスロック)。

1. `seq` に `2n - 1`(奇数 = 書き込み中)を Release で書く。
2. 本体をデータに書き、`len` を書く。
3. `seq` に `2n`(偶数 = 書き終わり)を Release で書く。

送り手は受け手を待たない。受け手がまだ読んでいる枠でも上書きする。

### 6.4 通知と読み出し

- 書き終わったら、送り手は購読者ごとの IPC 接続で、普通の Topic の push のフレームを送る。本体の説明に `shm` を付け、`body_len` は 0 にする(§3.1)。

```json
{"kind": "image", "width": 3840, "height": 2160, "format": "rgb8", "stride": 11520,
 "shm": {"region": "6f1c...", "slot": 1, "seq": 57, "len": 24883200}}
```

- 受け手は次の手順で本体を取り出す。
  1. 枠ヘッダの `seq` を Acquire で読み、`2n`(`n` は通知の `seq`)でなければ、上書きされたか書き込み中である(§6.5)。
  2. `len` バイトを自分の `DynamicImage` / `Vec` へコピーする。
  3. もう一度 `seq` を Acquire で読み、`2n` でなければ、コピーの最中に上書きされた。コピーした値は捨てる。
- 受け手は領域を読み取り専用で対応付けなければならない。受け手が送り手の領域を壊すことはできない。
- 受け手は `len`・`slot`・`stride × height` が領域の中に収まるかを確かめ、収まらなければエラーにする。

### 6.5 受け手が遅いとき

受け手は古いフレームを捨て、新しいフレームを優先する。

- 受け手の juiz は、IPC で shm 付きの Topic の push を受けたら、本体を読まずにすぐ応答を返す。通知(領域・枠・`seq` と説明)は Topic ごとの「最新の 1 件だけを持つ受け箱」に入れる。受け箱に前の通知が残っていたら、それを捨てて数える(`dropped`)。
- Topic ごとの配達のスレッドが受け箱から通知を取り出し、§6.4 の手順で本体を読んでから、今と同じく購読者へ配る。
- 読む前か読んでいる最中に上書きされていたら(§6.4 の 1 か 3)、そのフレームは捨てて数え(`overwritten`)、受け箱の次の通知を待つ。エラーにはしない。
- このため、B を使う Topic の push は、受け手の処理の終わりを待たない(A の push は今と同じく待つ)。

### 6.6 領域の作り方・渡し方・後始末

どの OS でも、送り手と受け手のプロセスが異常終了しても、ファイルや名前が残らないようにする。

| OS | 作り方 | 受け手への渡し方 | 後始末 |
|---|---|---|---|
| Linux | `memfd_create`(`MFD_CLOEXEC`・`MFD_ALLOW_SEALING`)、`ftruncate`、大きさを `F_SEAL_GROW`・`F_SEAL_SHRINK` で封じる | Unix ソケットの `SCM_RIGHTS` でファイル記述子を渡す | すべての記述子と対応付けが閉じれば OS が消す |
| macOS | `shm_open(O_CREAT \| O_EXCL, 0600)` を短い乱数の名前(31 バイト以内、例 `/jz.<pid>.<乱数>`)で作り、`ftruncate` の後すぐ `shm_unlink` | `SCM_RIGHTS` で記述子を渡す | 同上 |
| Windows | `CreateFileMappingW`(ページングファイル)、名前は `Local\juiz-shm-<region_id>`、作ったユーザーだけに許すセキュリティ記述子を付ける | 受け手が名前で `OpenFileMappingW` する | すべてのハンドルが閉じれば OS が消す |

- 領域を初めて使う接続では、送り手は最初の通知の前に、要求 `create` / `shm` / `attach`(`param` に `region`・`slots`・`slot_bytes`・`data_offset`)を送る。Unix ではこのフレームに記述子を添える。受け手は対応付けて、接続が閉じるまで持つ。
- 受け手は、知らない `region` を指す通知はエラーにする(送り手の不具合)。
- 送り手は、Topic が消えたときとブローカーを止めたときに領域を閉じる。受け手は接続が閉じたときに対応付けを外す。
- `SCM_RIGHTS` を送るために、Unix の IPC は `std::os::unix::net::UnixStream` の上に作るのがよい(ipc-broker.md §2.4)。名前で開く汎用のクレート(`shared_memory` など)は名前が残るので使わない。

### 6.7 枠が足りないとき

- `slot_bytes` が `auto` のとき、最初に B で送る本体の長さを 1 MiB の倍数に切り上げた値にする。
- 本体が `slot_bytes` より大きい push は A で送り、Topic ごとに最初の 1 回だけ警告をログに出して数える(`fallback`)。リングを作り直すことはしない(解像度を変えるなら conf に `slot_bytes` を書く)。

### 6.8 数え上げ

Topic の profile に、送り手と受け手のそれぞれで次の数を出さなければならない。管理画面と `juiz topic` で見られるようにする。

```json
"shared_memory": {"slots": 4, "slot_bytes": 33554432, "sent": 1200, "fallback": 0, "dropped": 3, "overwritten": 0}
```

### 6.9 #235 の実装で決めたこと

- **入口。** Topic は、転送先の BrokerProxy が共有メモリを扱えるとき(`supports_shared_memory`、今は IPC だけ)に、最初の 1 つの転送先のために本体をリングに書き、IPC の転送先すべてに同じ場所を送る(`topic_push_shared`)。B で送らないもの(§6.1 の 4、§6.7)と IPC 以外の転送先は、今までどおり `topic_push`(A)で送る。
- **リングを作る時。** 最初に B で送るとき。`slot_bytes` が auto なら、そのときの本体の長さで決まる。Topic が消えるときに閉じる。
- **attach。** `param` に `region`・`slots`・`slot_bytes`・`data_offset` に加えて `topic_name` を入れる(受け手が数え上げに枠の形を出すため)。受け手は領域ヘッダが `param` と合わなければエラー応答を返す。応答は `{"empty": true}`。Unix ではこのフレームのバイト列を `sendmsg` 1 回で記述子と一緒に送り、受け手は読み取りをすべて `recvmsg` にして、届いた記述子を接続ごとに順に取っておく。
- **push の応答。** 受け手は通知を受け箱に入れたら `{"empty": true}` を返す。知らない `region`・Topic の push 以外での共有メモリの本体はエラー応答。
- **ページの用意。** 毎フレームでページフォールトを払わないように、Linux は送り手・受け手とも `MAP_POPULATE` で対応付け、ほかの OS は送り手が作るときに各ページを 1 度触る。用意しないと 4K の 1 枠の最初の書き込みに約 20ms かかる(2 回目からは約 4ms)。
- **memfd の封印。** `F_SEAL_GROW`・`F_SEAL_SHRINK` に加えて `F_SEAL_SEAL` も付ける。
- **配達のスレッド。** 受け手の IPC ブローカーが Topic ごとに 1 本持つ。ブローカーを止めるときは知らせるだけで待たない(CoreBroker のロックの中で止めることがあり、配達中のスレッドがそのロックを待つため)。
- **数え上げ。** 送り手は `sent`・`fallback`、受け手は `dropped`・`overwritten` を足す。profile の `shared_memory` は、送り手では conf に設定があるとき、受け手では共有メモリで受け取ったときに出る。`slot_bytes` は決まるまで `"auto"`。今は Topic の profile(`system/profile` の `core_store.topics`)に出るだけで、管理画面の表示と CLI はまだ(`juiz topic` は無い)。
- **速さ(#230 のベンチ、別プロセスへの Topic、release、ms)。** B は publish が返るまでを縮めるが、受け手に届くまでは A とほぼ同じ。受け手で毎フレーム新しく確保した画像へのコピー(新しいページのフォールトを含む)が大半を占めるため。受け手のコピーをなくすのは C(§9)。#270 で内訳を測り、受け手の領域を使い回して 4K の届くまでを約 8〜11ms にした(§11)。

| | A: publish が返るまで | A: 届くまで | B: publish が返るまで | B: 届くまで |
|---|---|---|---|---|
| 720p | 1.2 | 1.3 | 0.6 | 1.2 |
| 1080p | 2.4 | 2.6 | 1.2 | 2.3 |
| 4K | 19.2 | 20.5 | 8.0 | 18.5 |

## 7. 既知の不具合と、直した後の振る舞い(#233 で直した)

#230 のベンチで見つかった 3 件。どれも #233 で直した。

| # | 今 | 直した後 |
|---|---|---|
| 1 | HTTP で引数に画像を送ると、PNG が 2MB を超える(1080p 以上)と届かない。axum の本文の既定の上限 2MB に当たり、`multipart_to_capsule_map` の `unwrap()` で panic して接続が切れる | HTTP ブローカーの本文の上限を manifest の `max_body_bytes` で決める(既定 256 MiB、4K の PNG が通る)。multipart が読めないときや上限を超えたときは panic せず、400 / 413 とエラーの JSON を返す |
| 2 | `HttpBrokerProxy` で画像を引数に渡すと、`From<CapsuleMap> for Value` の `extract_value().unwrap()` で panic する | 引数に Value 以外があれば、サーバーが受け付けている multipart(画像は `image/png`)で送る。`From<CapsuleMap> for Value` は Value 以外で panic せず、変換できない値はエラーにする(`TryFrom` に変える) |
| 3 | Topic は Value 以外を通さず、同じプロセス内でも `CapsulePtr is not available for Topic` のエラーになる | §5 のとおり、Image と Native も通す。HTTP・IPC・qmp の push でも画像を送れる |

1・2 で HTTP は画像を送れるようになるが、PNG のままなので速くはならない(§4)。

#233 の実装で決めたこと:

- 1: `option.http_broker.max_body_bytes` を HTTP ブローカーに渡す。multipart の部分の `Content-Type: application/json` は、JSON として読めればその値に、読めなければ文字列のままにする(以前は常に文字列にしていたので、pyjuiz が画像と一緒に送った数値が文字列で届いていた)。
- 2: `HttpBrokerProxy` は、引数がすべて Value なら今までどおり PATCH の JSON、画像があれば PUT の multipart で送る。`From<CapsuleMap> for Value` は `TryFrom` に変えた。
- 3: Topic の Process は、受け取った `CapsulePtr` をそのまま返す(`ProcessImpl` に、カプセルを複製せずに返す関数を持てるようにした)。転送先のブローカーにも同じ `CapsulePtr` を渡す。

## 8. Step との対応

| Step | issue | この文書の範囲 |
|---|---|---|
| 3 | #233 | §3 のフレーム(IPC)、§4 の IPC と HTTP、§5、§7 |
| 4 | #234 | §4 の qmp(実装済み) |
| 5 | #235 | §6(実装済み、§6.9) |
| 6 | #236 | pyjuiz の IPC クライアント(実装済み、ipc-broker.md §10)。C++ / Haskell の画像型と `bgr8` などは#253 に分けた(§10) |
| 6 | #253 | C++ / Haskell の画像(§10、実装済み) |
| 8 | #237 | リリース(qmp の非互換をリリースノートに書く) |

目標の目安: 別プロセスへの call の戻り値で、720p は 2ms 以下、1080p は 4ms 以下(A)。#233 の IPC で 720p 1.2ms、1080p 3.0ms、4K 12.7ms(§1.1 と同じクラウドの Xeon 4 コア、release。HTTP の 12〜16 倍速い)。4K の Topic の push は、生バイトの Unix ソケット(16ms)より速いこと(B)。#235 の B で 4K の publish は 8ms(A は 19ms)。受け手に届くまでは A と同じく約 19ms(§6.9)。どれも #230 のベンチに IPC と B を足して確かめる。

## 9. 対象外

- **C(受け手でもコピーしない)。** 共有メモリを指したままのカプセル(例 `Capsule::SharedBuffer`)、Rust の借りた画像、Python の `numpy.frombuffer`、C++ の外部データの `cv::Mat`。遅延評価(`Native`)や型(`juiz.Image`)との関係を決める必要があり影響が広いので、A・B の効果を測ってから別に判断する。
- **B を call の引数と戻り値に使うこと。** 戻り値の寿命(いつ枠を再利用してよいか)を決める必要がある。Topic で効果を確かめてから検討する。
- **Value の一部を本体に出すこと。** 辞書のフィールドにある画像や配列。datatype.md §3.3 で `image` は引数・戻り値の型そのものとしてだけ使えるので、今は要らない。
- **`bytes` を生バイトで送ること**(§3.4)。#236 でも扱わなかった。
- **HTTP でフレームを使うこと。** 必要になったら、`Content-Type: application/x-juiz-frame` で受け付ける形で足す。
- **別マシンへの共有メモリ。** qmp は A だけ。

## 10. C++ / Haskell / Zig の画像(#253・#576 で決めたこと)

C++ / Haskell のプラグインが画像(`Capsule::Image`)を引数で受け取り、戻り値で返せるようにした。プラグインは juiz と同じプロセスで動くので、画像は libjuiz_sdk の C ABI を通る。一度 `Capsule::Image` になれば Rust の画像と同じなので、IPC・qmp のブローカー越しには §3 のフレームの生バイトで渡り、Rust・Python・ほかの言語の Process とも接続できる。

### 10.1 C ABI(libjuiz_sdk、`juiz_sdk.h`)

既存の関数は変えず、足しただけ。

| 関数・型 | 内容 |
|---|---|
| `juiz_image` | `{uint32_t width, height, format, reserved; size_t stride; const uint8_t* data}`。`stride` は 1 行のバイト数で、`width × 1 画素のバイト数` 以上(行の終わりに余白があってよい) |
| `JUIZ_IMAGE_FORMAT_*` | 0〜9 は §3.4 の表と同じ並び(`L8`・`LA8`・`RGB8`・`RGBA8`・`L16`・`LA16`・`RGB16`・`RGBA16`・`RGB32F`・`RGBA32F`)。10 `BGR8`・11 `BGRA8` は送るときだけ使える |
| `capsule_ptr_is_image(cp)` | 値が画像か(Native の画像も含む) |
| `capsule_ptr_lock_as_image(cp, callback, arg)` | 画像を**複製せずに** callback の間だけ貸す(その間は値がロックされる。`stride` は余白なし)。画像でなければ `JUIZ_CAPSULE_TYPE_ERROR`(-401)、表にない形式なら `JUIZ_IMAGE_FORMAT_ERROR` |
| `capsule_set_image(cp, image)` | 画像を複製して戻り値に入れる。行の余白を取り除き、`BGR8` / `BGRA8` は赤と青を入れ替えて `RGB8` / `RGBA8` にする。合わなければ `JUIZ_IMAGE_FORMAT_ERROR`(-704、理由はログ) |

- 16 bit・f32 の形式の画素はホストのバイト順(フレームはリトルエンディアンだが、C ABI はプロセスの中なのでホストの順のまま)。
- `bgr8` をフレームの形式(§3.4)や `DynamicImage` に足さなかったのは、`image` クレートに BGR の形式がなく、足すと Rust・Python・HTTP(PNG)のすべてで扱いを決める必要があるため。並べ替えは 720p で 1ms 未満で、どのみち複製は 1 度起きる。

### 10.2 C++(cppjuiz、`juiz/image.h`・`juiz/opencv.h`)

- `juiz::Image`(画素を持つ。行の余白なし)、`juiz::ImageView`(借りた画像)、`juiz::PixelFormat`、`juiz::ImageFormatError`(Process の関数から投げると `JUIZ_IMAGE_FORMAT_ERROR`)。
- manifest は `ProcessManifest::add_image_arg(name, description)`(Rust の `add_image_arg` と同じく `type_name` は `Image`、既定値は空のオブジェクト)。
- Process / ContainerProcess の関数の引数に `juiz::Image` か `const juiz::Image&` を書くと、届いた画像を 1 度複製して受け取る。戻り値を `std::optional<juiz::Image>` にすると、`capsule_set_image` で返す。複製せずに読みたいときは `juiz::with_image(cm, name, f)` で callback の間だけ借りる。
- `juiz/opencv.h`(OpenCV の core だけを使う。include しなければ OpenCV は要らない): `to_mat`(BGR の並びの `cv::Mat` に複製)、`from_mat`(BGR の並びの `cv::Mat` から複製。8 bit は `BGR8` / `BGRA8` のまま持ち、返すときに libjuiz_sdk が並べ替える。ROI のように行の余白がある Mat も受け付ける)、`wrap_mat`(複製せずに包む。色の並びは juiz のまま)。

### 10.3 Haskell(hsjuiz、`Juiz.Image`)

- `Image`(`imageWidth`・`imageHeight`・`imageFormat`・`imageStride`・`imageData :: ByteString`)、`PixelFormat`(`L8` 〜 `RGBA32F`、`BGR8`・`BGRA8`)、`newImage`(余白なしの画像を作る。バイト数が合わなければ `Left`)、`bytesPerPixel`。
- manifest は `addImageArg 名前 説明`。Process の引数を `Image` にすると受け取り(`ByteString` に複製する)、結果を `Image` にすると返す。
- `FromCapsule` に既定の実装のあるメソッド `fromArgument`、`ToCapsule` に `toResult` を足した(今のインスタンスは変えなくてよい)。型なしの引数は、届いた値が画像なら `ArgImage` として読み、`Image` 以外の型では変換エラーになる。`Image` を辞書の中(`[Image]` など)には入れられない(datatype.md §3.3)。

### 10.4 テストと手元の数字

- `juiz_core/tests/integration/plugins/image.rs`: C++(`examples/cpp/component/cpp_image_component`)と Haskell(`examples/haskell/src/ImageComponent.hs`)で、10 形式の引数と戻り値、`BGR8` で返した画像が `RGB8` になること、画像の後ろに続く引数、ContainerProcess、C++ ↔ Haskell の接続(Composite)を、同じプロセスの中と IPC ブローカー越し(720p を含む)で確かめる。OpenCV があれば `cpp_image_opencv_component` で `to_mat` / `from_mat` の往復(ROI を含む)も確かめる(無ければ飛ばす)。
- `juiz_sdk/src/value/image_converter.rs` の単体テスト: 余白のある `BGR8`、16 bit のバイト順、不正な画像。

### 10.5 Zig(zigjuiz、`juiz.Image`、#576)

- `juiz.Image`(`width`・`height`・`format: juiz.PixelFormat`・`stride`・`data: []const u8`)、`juiz.PixelFormat`(`l8` 〜 `rgba32f`、送るときだけの `bgr8`・`bgra8`。値は `JUIZ_IMAGE_FORMAT_*` と同じ)、`juiz.Image.init`(余白なしの画像を作る。バイト数が合わなければ `error.ImageFormat`)・`row`・`clone`、`PixelFormat.bytesPerPixel`。
- Process / Container を作る関数 / ContainerProcess の引数の struct に `juiz.Image` のフィールドを書くと、マニフェストの `type_name` は `Image`、`default` は空のオブジェクト(Rust・C++ の `add_image_arg` と同じ)。届いた画像は `capsule_ptr_lock_as_image` で借り、呼び出しの arena に 1 度複製して渡す(C++ の `juiz::Image` で受けるときと同じ)。呼び出しの後も持つときは `clone` で自分のアロケータに複製する。画像でない値なら -1102(`expected an image`)。
- 戻り値を `juiz.Image`(か `!juiz.Image`)にすると、`capsule_set_image` で複製して返す(行の余白は取り除き、`bgr8`・`bgra8` は `rgb8`・`rgba8` に並べ替える)。`stride` が幅より小さいか `data` が足りなければ `JUIZ_IMAGE_FORMAT_ERROR`(-704)。
- 複製せずに借りる API(C++ の `juiz::with_image`)はまだ無い(必要になってから)。
- テスト: `examples/zig/src/image_component_zig.zig`(image_component_zig)を §10.4 の `juiz_core/tests/integration/plugins/image.rs` に加え、C++ と同じ Process と Container を同じプロセスの中と IPC ブローカー越しで確かめ、C++ → Zig・Zig → C++ の接続(Composite)も確かめる。

## 11. 受け手の内訳と、安い対策(#270)

C(§9)に手を付ける前に、B の受け手で 4K に約 19ms かかる内訳を測り、公開 API を変えずにできる対策を入れた。4K 60fps はまだ想定しない。

### 11.1 受け手の内訳の数え上げ

受け手の配達のスレッド(`shm_delivery.rs` の `deliver_loop`)が、1 フレームごとに次を測り、Topic の profile の `shared_memory` に合計を足す。

| キー | 中身 |
|---|---|
| `received` | 共有メモリから読んで Topic に push した数 |
| `reused` | そのうち、使い終わった画像の領域に写せた数(§11.2) |
| `receive_copy_ns` | 共有メモリから受け手の画像へのコピー。確保とページフォールトを含む |
| `receive_page_faults` | コピーの間に起きたページフォールト(minor)の数。Linux だけ(`getrusage(RUSAGE_THREAD)`)、ほかの OS は 0 |
| `receive_push_ns` | 受け手の Topic への push。subscribe した Process の実行を含む |

`bench::image_transfer` は、この差から 1 フレームあたりの平均を出す(「Topic B の受け手の内訳」の表)。

### 11.2 受け手の領域の使い回し

受け手は毎フレーム新しい `Vec` を確保して共有メモリから写していた。4K(約 25MB)だと確保は毎回 `mmap` になり、写すときに約 3,500 回のページフォールトが起きる。

- 配達のスレッドは届けた画像の `CapsulePtr` を古い順に 2 つまで持っておき、次のフレームを読む前に、ほかに参照が無くなったもの(`try_into_capsule` が成功するもの)を探す。大きさと形式が同じなら、その領域へ写す(`frame::capsule_from_body_bytes_reusing`)。合わなければ今までどおり新しく確保する。
- 1 つ前のものは使い回せない。Topic の Process(入口と memo)と、subscribe した Process の引数が、最後に届いた値を持ち続けるため。使い回せるのは 2 つ前より古いもの。
- 参照が残っていれば写さないので、誰かが持っている画像が書き換わることはない。持っておく分、受け手の画像が最大 1 枚多くメモリに残る。

### 11.3 数字(#230 のベンチ、クラウドの Xeon 4 コア、release、1 フレームあたり ms)

| | 使い回し前: コピー | ページフォールト [回] | push | B: 届くまで | 使い回し後: コピー | ページフォールト [回] | 使い回せた割合 | B: 届くまで |
|---|---|---|---|---|---|---|---|---|
| 720p | 0.48 | 39 | 0.05 | 1.36 | 0.30 | 26 | 96% | 1.03 |
| 1080p | 1.26 | 112 | 0.04 | 2.49 | 1.00 | 113 | 93% | 2.16 |
| 4K | 11.26 | 3,488 | 0.50 | 18.64 | 4.98 | 1,013 | 83% | 8.01 |

- 4K の届くまで(約 19ms)は、送り手の publish(約 7ms)+ 受け手のコピー(約 11ms)+ push(1ms 未満)でほぼ説明できる。通知の往復と push は小さい。
- 使い回し後の 4K のコピー約 5ms は、25MB を写す時間そのもの。使い回せた割合が 100% でないのは、大きさが変わった直後(ベンチの最初の数フレーム)は使い回せないため。表のページフォールトとコピーの平均には、使い回せなかったフレームの分も入っている。
- 同じ条件でもう 1 度測ると、使い回し後の 4K はコピー 5.79ms、届くまで 10.64ms だった(publish 側のばらつきが大きい)。
- 720p・1080p はもともと確保が malloc の中で使い回されていて(ページフォールトが少ない)、効果は小さい。

### 11.4 Python のプラグインとの画像の受け渡し

`python_plugin.rs` の `image_to_pyany`(Rust の画像 → PIL)と `pil_to_image`(PIL → Rust の画像)を直した。

- **Rust → PIL。** 以前は呼ぶたびに、使わない BMP への書き出し、変換用の Python コードのコンパイル、`PyBytes` への複製をしてから、モードを `'RGB'` に決め打ちして `Image.frombytes` していた。グレースケールや RGBA は `not enough image data` などで落ちていた(テストで確認)。今は変換用のコードを 1 度だけコンパイルし(`PyOnceLock`)、画素を複製せずに読み取り専用の `memoryview` で見せて `frombytes` する。モードは `l8`→`L`、`la8`→`LA`、`rgb8`→`RGB`、`rgba8`→`RGBA`、`l16`→`I;16`。PIL に無い形式は 8 ビットにする(`la16`→`LA`、アルファ付き→`RGBA`、ほか→`RGB`)。
- **PIL → Rust。** 以前は毎回 PNG に圧縮して展開していた。今は `L`・`LA`・`RGB`・`RGBA`・`I;16` を `tobytes()` のバイト列のまま受け取る。ほかのモード(`P`・`1`・`F` など)は今までどおり PNG を通す。
- テストは `tests/integration/plugins/python/image.rs`(形式ごとのモードと画素、行って戻って同じになること)。

数字(`plugins::python::image` のベンチ、RGB、5 回中の最短、ms。Rust の Process が返す画像を Python の Process に渡す Composite で測り、Rust の Process だけの時間を引いたもの):

| | 直す前: Python へ渡す | 直す前: Python から受け取る | 直した後: 渡す | 直した後: 受け取る |
|---|---|---|---|---|
| 720p | 9.5 | 22.3 | 0.5 | 0.9 |
| 1080p | 22.7 | 52.2 | 1.1 | 1.8 |
| 4K | 86.7 | 183.0 | 22〜25 | 1〜4 |

- 4K の渡す分の約 20ms は PIL の中での確保(PIL は RGB を 1 画素 4 バイトで持つので約 33MB)のページフォールト。同じことを Python だけで測ると約 4ms で、juiz では Python の Process を別スレッドから呼ぶため確保の使い回しが効きにくい。PIL の `PILLOW_BLOCKS_MAX`(例 `8`)を環境変数で与えると渡す分は約 5ms になるが、受け取る分が増える(1080p で約 6ms)ので、juiz からは設定しない。

### 11.5 段階 C を改めて検討するか

今は検討しない。4K の届くまでは使い回しで約 8〜11ms(30fps の 1 フレーム 33ms に十分収まる)になり、残りは送り手の書き込みと受け手のコピーがおよそ 4〜5ms ずつ。C で受け手のコピーをなくしても縮むのは約 5ms で、影響の広さ(§9)に見合わない。4K 60fps(1 フレーム 16.7ms で、ほかの処理の時間を残す必要がある)を想定するとき、または Python で受け手の画像を `numpy` で直接見たいときに改めて検討する。

