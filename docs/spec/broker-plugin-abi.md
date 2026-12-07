# ブローカーのプラグインの C ABI 仕様

- 状態: 確定(ブローカーの C ABI 化 Step 0、issue #635、2026-11-27)
- 親 issue: #634。計画と経緯はプロジェクトの計画書 zenoh-broker-repo-plan.md(2026-11-26 確定)にある
- 関連: フレーム形式 [large-data.md](large-data.md) §3、Topic の口(§16)を使う ROS 2 ブローカー [ros2-broker.md](ros2-broker.md)(#664)、Process などの C ABI [rust-plugin-abi.md](rust-plugin-abi.md)(形をそろえる。§12 の表をこの文書で直した)、Zenoh ブローカー [zenoh-broker.md](zenoh-broker.md)(Step 2 で載せ替える)、アプリ配布形式 [app-package.md](app-package.md) §6.3・§12.1、`juiz sdk install`(juiz_app の `sdk.rs`、#548)
- この文書は Step 1〜7(#636〜#641、site#127)の実装の基準になる。実装で仕様を変えるときは、同じ PR でこの文書を直す
- 「しなければならない」「エラーにする」は必須の規則、「してよい」は任意を表す

## 1. 目的と用語

ブローカーを、juiz と違う rustc・違う juiz_sdk の版でビルドしても読み込めるようにする。そうすると、ビルド済みのブローカーを OS ごとのアーカイブで配り、`juiz broker install <名前>` で後から入れられる。juiz 本体には Zenoh などの重い依存を入れずに済む。

今のブローカーのプラグインは Rust ABI で、`BrokerFactory` / `BrokerProxyFactory` の trait と `CoreBrokerPtr` をそのまま受け渡している(rust-plugin-abi.md §12)。ホストと同じ rustc・juiz_sdk の版でなければ読めない。

一方、qmp・Zenoh のサーバーとプロキシがしていることは、どちらも **JZF1 フレーム(large-data.md §3)を 1 つ送って 1 つ受け取る** ことだけで、フレームの組み立て・読み取り・自分宛ての ID の書き換え・CRUDBroker への振り分けは種類によらず同じ。そこで、その共通の部分をホスト(juiz_core)に置き、プラグインには **フレームのバイト列を運ぶことだけ** を任せる。

| 用語 | 意味 |
|---|---|
| C ABI のブローカー | この文書の入口(`broker_factory_cabi`、§3)を持つプラグイン |
| Rust ABI のブローカー | 今の `broker_factory` / `broker_proxy_factory`(`extern "Rust"`)だけを持つプラグイン |
| ホスト | ブローカーを読み込む juiz(juiz_core) |
| サーバー | 要求を受けて応答を返す側。今の `Broker`(`CRUDBrokerRunner`) |
| クライアント | 要求を送って応答を受け取る側。今の `BrokerProxy`(`CRUDBrokerProxyAdapter`) |
| フレーム | large-data.md §3.1 のバイト列そのもの(先頭の `"JZF1"`・長さ・ヘッダ・本体)。プラグインは中を読まない |
| 読み口 | プラグインが用意し、ホストがフレームのバイト列を引き出す口(`juiz_frame_reader`、§4) |
| 書き口 | プラグインが用意し、ホストがフレームのバイト列を書き込む口(`juiz_frame_writer`、§4) |
| グルー | juiz_sdk の中の、プラグイン側の C の入口と Rust の trait をつなぐ部分(§8) |
| ブローカーの ABI の版 | この文書の入口の表と関数の形の版。最初は `1`(§9)。rust-plugin-abi.md の版とは別に数える |
| 置き場所 | `juiz broker install` が入れる場所 `~/.juiz/brokers/<名前>/<版>/`(§10) |

## 2. 基本方針

1. **境界はバイト列と C の関数だけ。** rust-plugin-abi.md §2 の 1 と同じ。Rust の型(`Value`・`CapsuleMap`・`JuizResult`・trait object)は境界を越えない。manifest は JSON のバイト列で渡す。
2. **プラグインはフレームを運ぶだけ。** フレームを作る・読む、`localize_request`(自分宛ての ID の書き換え、§6.3)、`CRUDBroker` への振り分け、エラー応答のフレームを作ること、id の照合は、ホストの共通の処理にする。プラグインはフレームの形を知らなくてよい(長さだけを知る)。
3. **境界でコピーを増やさない。** 今の qmp・Zenoh と同じ回数(送り手の値から通り道へ 1 回、通り道から受け手の最終的な領域へ 1 回)に収める。受け取りは、ホストが最終的な領域を用意してプラグインにそこへ直接書かせる(読み口、§5.1)。送り出しは、ホストがプラグインの用意した領域(共有メモリなど)へ直接書く(書き口、§5.2)。
4. **プラグインは juiz_core に依存しない。** グルーは juiz_sdk に置く。juiz_core の feature にも rustc にも縛られない。
5. **ホストはブローカーの ABI の版の数字だけを比べる。** rustc と juiz_sdk の版は比べない(ログに出すだけ)。
6. **panic は境界を越えない。** 両側とも、相手から呼ばれる関数の中身を `catch_unwind` で囲む(§7.2)。
7. **要求と応答だけ。** サーバーから相手へ一方的に送る形(Zenoh の put / subscribe など)は ABI に入れない(§13)。Topic の push は今までどおり要求・応答で運ぶ。(#665 で変更)juiz の外のミドルウェア(ROS 2 など)と Topic をやり取りする口だけを §16 で足した。juiz 同士の Topic の push は今までどおり要求・応答。
8. **今の Rust ABI のブローカーも当面読める。** qmp のプラグインなど(§11)。

## 3. 入口

### 3.1 シンボル

C ABI のブローカーは、cdylib に次の 1 つのシンボルを置く。

```rust
#[no_mangle]
pub extern "C" fn broker_factory_cabi() -> *const JuizBrokerEntry;
```

- 引数を取らず、プラグインの中の `static` な入口の表(§3.2)へのポインタを返す。表はプラグインを外すまで有効でなければならない。null を返してはならない。
- 1 つの cdylib に置けるブローカーの種類は 1 つ。種類名は `info` の `type_name`(§3.3)。
- 移行のあいだ、同じ cdylib に Rust ABI の `broker_factory` / `broker_proxy_factory` / `broker_factory_build_info` を並べて置いてよい(§11)。

### 3.2 入口の表

```c
/* プラグイン側が static に置く。並びと型を変えるときは ABI の版を上げる(§9.1) */
typedef struct juiz_broker_entry {
    uint32_t abi_version;   /* この表の ABI の版。今は 1 */
    uint32_t struct_size;   /* sizeof(juiz_broker_entry)。後ろに項目を足すときに使う */
    const char* abi_marker; /* "juiz_broker_abi=1;"(§9.3) */

    /* プラグインの情報の JSON を out に書く(§3.3)。ほかのどの関数より先に呼んでよい */
    int64_t (*info)(const juiz_bytes_sink* out);
    /* 読み込んだ直後に 1 回だけ呼ぶ。ホストのログの口などを渡す(§3.4) */
    int64_t (*init)(const juiz_broker_host_services* services, const juiz_bytes_sink* error);

    /* サーバー(§5.3) */
    int64_t (*server_start)(juiz_bytes manifest_json, const juiz_broker_server_host* host,
                            void** handle, const juiz_bytes_sink* name,
                            const juiz_bytes_sink* error);
    void (*server_stop)(void* handle);

    /* クライアント(§5.4) */
    int64_t (*client_connect)(juiz_bytes manifest_json, void** handle,
                              const juiz_bytes_sink* error);
    int64_t (*client_request)(void* handle, const juiz_frame_source* request,
                              const juiz_frame_receiver* response,
                              const juiz_bytes_sink* error);
    void (*client_close)(void* handle);
} juiz_broker_entry;
```

- 関数ポインタはすべて null であってはならない。ホストは null があれば読み込みをエラーにする(`BrokerPluginLoadError`、§7.3)。サーバーだけ・クライアントだけのブローカーは今は作らない(片方しか無いと、その種類の ID を使った呼び出しの半分が通らないため)。
- ホストは `abi_version` を最初に読み、知らない版なら残りを読まずにエラーにする(§9.2)。
- `struct_size` が、ホストの知っている大きさより小さければエラー、大きければ知っている部分だけを使う。
- Rust では `#[repr(C)] pub struct JuizBrokerEntry` として juiz_sdk の `juiz_sdk::broker_cabi` に置く(Step 1)。`juiz_bytes`・`juiz_bytes_sink` は rust-plugin-abi.md §4 と同じもの(`juiz_sdk::cabi` の型)を使う。

### 3.3 `info` の JSON

```json
{
  "type_name": "zenoh",
  "abi_version": 1,
  "plugin_name": "juiz_zenoh_broker",
  "plugin_version": "0.1.0",
  "build_info": "juiz_sdk=0.3.0;rustc=rustc 1.91.0 (f8297e351 2025-10-28)",
  "default_port": 7448
}
```

| キー | 必須 | 意味 |
|---|---|---|
| `type_name` | ○ | ブローカーの種類名。conf の `type_name` と ID の頭(`zenoh://…`)になる。英小文字・数字・`_` で、英小文字で始まる。組み込みの `http`・`ipc`・`qmp` と同じ名前でもよい(§6.4 の順で決まる) |
| `abi_version` | ○ | 表の `abi_version` と同じ値。違えばエラー。道具が表を読まずに版を知るために置く |
| `plugin_name` | ○ | プラグインの名前(クレート名など)。ログと `juiz broker list` に出す |
| `plugin_version` | ○ | プラグイン自身の版(semver)。juiz の版とはそろえない |
| `build_info` | | `juiz_sdk::build_info` の文字列。ホストはログ(debug)に出すだけで比べない |
| `default_port` | | conf にポートを書かないときに使うポート。ホストが仮の名前と案内の文に使う(§5.3) |
| `topic` | | Topic の口の版(今は `1`)。あればホストが Topic の口を使う(§16.1、#665 で追加) |
| `topic_encodings` | | Topic の値の形の一覧(§16.11、#672 で追加) |
| `service` | | Process の口の版(今は `1`)。あればホストが Process の口を使う(§17.1、#673 で追加) |

知らないキーは無視する。

### 3.4 `init` とホストのサービス

```c
typedef struct juiz_broker_host_services {
    uint32_t abi_version;     /* 1 */
    uint32_t struct_size;
    void* ctx;
    /* level: 1 error / 2 warn / 3 info / 4 debug / 5 trace。target・message は UTF-8 */
    void (*log)(void* ctx, uint32_t level, juiz_bytes target, juiz_bytes message);
    uint32_t max_level;       /* この値より大きい level は送らなくてよい */
} juiz_broker_host_services;
```

- ホストは読み込んだ直後、`info` の後・ほかの関数の前に `init` を 1 回だけ呼ぶ。`services` はプロセスが終わるまで有効。
- グルーは `log` を Rust の `log` クレートのロガーとして据え(`log::set_boxed_logger`、すでに据えてあれば何もしない)、プラグインの中の `log::info!` などをホストのロガーへ流す。Process の C ABI(rust-plugin-abi.md §13)ではまだ流していないが、ブローカーは自分のスレッドで動き、そのエラーが通信の失敗の原因を知る唯一の手がかりになることが多いので、最初から入れる。
- `init` が負の値を返したら、ホストは読み込みをエラーにする。

## 4. 構造体

`juiz_bytes`・`juiz_bytes_sink` は rust-plugin-abi.md §4 と同じ。

```c
/* 読み口。プラグインが用意し、ホストがフレームを引き出す */
typedef struct juiz_frame_reader {
    void* ctx;
    uint64_t len;   /* フレームの長さ(バイト)。わからなければ UINT64_MAX */
    /* buf に最大 cap バイトを書き、書いた数を *n に入れる。*n == 0 はフレームの終わり */
    int64_t (*read)(void* ctx, uint8_t* buf, size_t cap, size_t* n);
} juiz_frame_reader;

/* 書き口。プラグインが用意し、ホストがフレームを書き込む */
typedef struct juiz_frame_writer {
    void* ctx;
    /* bytes を全部書く。足りなければ負の値 */
    int64_t (*write)(void* ctx, juiz_bytes bytes);
} juiz_frame_writer;

/* 送るフレーム。ホストが用意し、プラグインが書き口を渡して書かせる */
typedef struct juiz_frame_source {
    void* ctx;
    uint64_t len;   /* フレームの長さ(バイト)。必ずわかる */
    /* フレームを writer に書く。書き終えるまで戻らない。1 回だけ呼んでよい */
    int64_t (*write_to)(void* ctx, const juiz_frame_writer* writer);
} juiz_frame_source;

/* 受け取ったフレームの渡し先。ホストが用意し、プラグインが読み口を渡す */
typedef struct juiz_frame_receiver {
    void* ctx;
    /* reader からフレームを読み終えるまで戻らない。1 回だけ呼んでよい */
    int64_t (*receive)(void* ctx, const juiz_frame_reader* reader);
} juiz_frame_receiver;

/* サーバーの応答の送り先。プラグインが用意し、ホストが送るフレームを渡す */
typedef struct juiz_frame_sender {
    void* ctx;
    /* frame を送る。プラグインは frame->write_to を中で呼ぶ。1 回だけ呼ぶ */
    int64_t (*send)(void* ctx, const juiz_frame_source* frame);
} juiz_frame_sender;

/* サーバーにホストが渡す表(§5.3) */
typedef struct juiz_broker_server_host {
    uint32_t abi_version;     /* 1 */
    uint32_t struct_size;
    void* ctx;
    /* 要求を 1 つ処理する。request から要求を読み、reply に応答を送ってから戻る */
    int64_t (*handle)(void* ctx, juiz_bytes peer_addr,
                      const juiz_frame_reader* request, const juiz_frame_sender* reply);
    /* 取り込む Topic の一覧 (topic_imports) が変わったことを知らせる (§16.10)。
       struct_size がこの項目を含むときだけある */
    void (*topic_imports_changed)(void* ctx);
} juiz_broker_server_host;
```

- 整数・ポインタの幅は C と同じ(`size_t` は `usize`、`uint64_t` は `u64`、`int64_t` は `i64`)。
- 構造体と、その中のポインタが指す先は、それを渡した関数の呼び出しが終わるまで有効。呼ばれた側は呼び出しの後まで持ってはならない(`juiz_broker_server_host` と `juiz_broker_host_services` だけは例外で、それぞれ `server_stop` が戻るまで・プロセスが終わるまで有効。§16 の `juiz_topic_sink` も例外で、`topic_unsubscribe` が戻るまで有効)。
- 関数ポインタは `extern "C"`。どの関数も panic を外に出してはならない(§7.2)。
- 読み口の `read` は、長さが `len` のときに合わせて `len` バイトを返したら `*n == 0` を返す。`len` より多く返してはならない。ホストは `len` を超えて読まない。
- 読み口・書き口の関数は、渡した関数の呼び出しのあいだ、ホストの 1 つのスレッドから順に呼ばれる(同時には呼ばれない)。

## 5. フレームの運び方

### 5.1 受け取り(プラグイン → ホスト): 読み口

受け取ったフレームは、プラグインが読み口(`juiz_frame_reader`)にしてホストに渡す。クライアントの応答(`juiz_frame_receiver::receive`)と、サーバーの要求(`juiz_broker_server_host::handle` の `request`)の 2 か所。

1. ホストは読み口からまず先頭の 4 + 4 バイトとヘッダを読み、ヘッダの `bodies` の説明から、本体ごとに **最終的な** `Vec<u8>` / `Vec<u16>` / `Vec<f32>` / `Vec<i64>` / `Vec<f64>` を確保する(large-data.md §3.6、rust-plugin-abi.md §5.3 の `FrameReceiver` と同じ。#339 の画像の領域の使い回しも効く)。
2. ホストは本体の領域のポインタを `buf` にして `read` を呼び、**プラグインがその領域へ直接書く**。通り道(ソケット・Zenoh の `ZBytes` の断片・共有メモリ)から受け手の最終的な領域への写しの 1 回だけで、境界でのコピーは増えない。
3. ホストは `len`(わかるとき)を見て、上限(large-data.md §3.5、manifest の `max_frame_bytes`)を超えるなら読む前にエラーにする。
4. ホストはフレームを読み終えるか、途中でエラーにすると戻る。途中でやめたとき、残りのバイト列の後始末(ストリームの読み飛ばし・接続を閉じる)はプラグインがする。

プラグインは JZF1 の区切りを知らなくてよい。ストリーム(TCP など)のプラグインは、送るときに `juiz_frame_source::len` を自分の形で前に付け、受け取るときにその長さを `len` にして読み口を作る。

### 5.2 送り出し(ホスト → プラグイン): 書き口

送るフレームは、ホストが `juiz_frame_source` にしてプラグインに渡す。クライアントの要求(`client_request` の `request`)と、サーバーの応答(`juiz_frame_sender::send` の `frame`)の 2 か所。

1. プラグインは `len` を見て送り先の領域を用意する。共有メモリ(Zenoh の `ZShmMut` など)なら `len` バイトを確保する。ソケットならそのまま書いてよい。
2. プラグインは自分の書き口(`juiz_frame_writer`)を作り、`write_to(ctx, writer)` を呼ぶ。
3. ホストは先頭・ヘッダ・各本体の長さと本体を、順に `write` で書く。画像の本体は、カプセルをロックしたままその画素を直接指すバイト列で渡す(rust-plugin-abi.md §5.2 と同じ)。**ホストの値からプラグインの領域への写しの 1 回だけ** で、ホストの中で 1 つのバッファにまとめる複製はしない。
4. `write` の合計はちょうど `len` になる。ホストは `len` と違う長さを書いてはならない。

これが計画の「プラグインが共有メモリの領域を貸して、ホストが書く口」にあたる。領域を確保するのも、その領域を何に使うかもプラグインが決め、ホストは書くだけ。

### 5.3 サーバー

```text
ホスト                                   プラグイン
  | server_start(manifest, host) ------->  listen、受け取りのスレッドを作る
  | <------------------------------- 0 と実際の名前(name)
  |                                        要求が来る(プラグインのスレッド)
  | <--- host->handle(peer, reader, sender)
  |  reader から要求を読む(§5.1)
  |  localize_request(§6.3)、CRUDBroker で処理
  |  sender->send(source) ------------->  source->write_to(書き口)で応答を書く(§5.2)、送る
  | ---- handle が 0 を返す ----------->
  | server_stop(handle) ---------------->  受け取りをやめ、処理中の handle が戻るまで待つ
```

- `server_start` は、待ち受けを始められた(ポートを開けた)ところで戻る。待ち受けに失敗したら負の値とエラー文を返す。今の qmp・Zenoh のように「log に出して何もしない」はしない(app-package.md §16.4 の、`start_brokers` のエラーに理由を載せる方針と同じ)。
- 待ち受けるポートが使用中で失敗したときは `JUIZ_BROKER_ADDR_IN_USE`(§7.1)を返してよい(#660)。ホストはこれを受けたときだけ、manifest の `port_fallback`・`adopt_master` に従って(app-package.md §16)`port` と `name` を変えた manifest で `server_start` を呼び直すか、起動を止める。使用中の相手が juiz かは、同じプラグインのクライアント(`client_connect`・`client_request`)で `system/profile` を読んで確かめる(§16.3、1 秒)。`port` が無く `default_port` も無いときは呼び直さない。`JUIZ_BROKER_ADDR_IN_USE` を返さないブローカーには、ホストはポートの扱いをしない(エラーをそのまま返す)。`port_fallback`・`adopt_master` の書き誤りは、使用中でなくても起動を止める。
- `name` には、実際に待ち受けた住所(`<host>:<port>`、IPv6 は `[<addr>]:<port>`、`0.0.0.0` は `127.0.0.1` に直す)を書く。ホストはそれで `update_broker_name` してから起動済みにする。今の qmp・Zenoh の `on_start` がしていることを、ホストの共通の処理に移す。
- manifest に `name` が無いとき、ホストは `server_start` を呼ぶ前の仮の名前を `<host>:<port>`(`host` の既定は `0.0.0.0`、`port` の既定は `info` の `default_port`)にする。`default_port` も無ければ `<type_name>` にする。
- `handle` はプラグインのスレッドから呼ぶ。**同時にいくつ呼んでもよい**(ホストは要求ごとに並行に処理する、#356)。`handle` は Process の実行が終わるまで戻らないので、プラグインは非同期のランタイムのワーカーの中ではなく、ブロックしてよいスレッドから呼ばなければならない。
- `handle` の中から、ホストは `sender->send` をちょうど 1 回呼ぶ。要求を処理できなかったときも、エラー応答のフレーム(large-data.md §3.2 の `kind: error`)を作って送る。
- `handle` の戻り値:
  - `0`: 応答を送った(エラー応答を含む)。
  - `JUIZ_BROKER_FRAME_ERROR`: 要求のフレームが読めなかった。ホストは読めたところまでで id がわかればその id で、わからなければ id 0 でエラー応答を送ろうとする(`len` が上限を超えて読まなかったときも id 0)。クライアントのホストは、id 0 の `kind: error` の応答を id の食い違いにせず、その文のエラーにする。区切りがわからなくなったかもしれないので、ストリームのプラグインはその接続を閉じる。
  - `JUIZ_BROKER_SEND_FAILED`: `sender->send` が負の値を返した(応答を送れなかった)。
- `peer_addr` は相手の住所(`<ip>:<port>`、UTF-8)。わからなければ長さ 0。ホストは `SocketAddr` として読めれば `on_capsule_map_request` の `requesting_host_addr` に渡す(今の qmp と同じ)。
- `server_stop` は、受け取りをやめ、処理中の `handle` がすべて戻るのを待ってから戻らなければならない。戻った後、プラグインは `host` の関数を呼んではならない。ホストは `server_stop` の後に `host` の `ctx` を捨てる。
- 1 つのプラグインで `server_start` を何度呼んでもよい(conf の `brokers` に同じ種類を 2 つ書いたとき)。`handle` ごとに独立でなければならない。

### 5.4 クライアント

```text
ホスト                                       プラグイン
  | client_connect(manifest) -------------->  つなぐ(遅らせてもよい)
  | <------------------------------------ 0 と handle
  | client_request(handle, source, receiver)
  |                                           source->write_to(書き口)で要求を書く(§5.2)、送る
  |                                           応答を待つ
  | <--- receiver->receive(reader)
  |  reader から応答を読む(§5.1)
  | ---- receive が 0 を返す ------------->
  | <------------------------------------ client_request が 0 を返す
  | client_close(handle) ------------------>  切る
```

- `client_connect` は manifest(conf の `broker_proxies` の項目、または ID から作った `{"type_name": …, "name": <host:port>}`)を受け取る。接続を開くのは最初の `client_request` まで遅らせてよい。
- `client_request` は応答を受け取り終えるまで戻らない(ブロックする)。ホストは非同期のランタイムのワーカーの中からは呼ばない(`spawn_blocking` などで呼ぶ)。プラグインの中の tokio はホストの tokio とは別のもの(cdylib に静的にリンクされる)なので、今の Zenoh のプロキシのように「ホストのランタイムの中では `wait()` を使えない」ことは起きない。
- **同じ `handle` で、同時にいくつ呼んでもよい**(`BrokerProxy` は `RwLock` の読みで呼ばれる、#362)。プラグインは `handle` をスレッドをまたいで安全に使えるようにしなければならない。
- プラグインは要求を送った後、応答が来たら `receiver->receive` をちょうど 1 回呼ぶ。来なければ呼ばずにエラーを返す。
- 待ち時間はプラグインが決める(manifest の `timeout_ms`、既定は種類ごと)。過ぎたら `JUIZ_BROKER_TIMEOUT` を返す。
- 応答の id が要求の id と同じか、`kind: error` の応答を `BrokerProxyRemoteError` にすることは、ホストがする(今の qmp・Zenoh のプロキシと同じ)。
- `client_close` は、その `handle` の `client_request` がすべて戻った後にだけ呼ぶ(ホストが保証する)。戻った後、`handle` は使わない。

### 5.5 manifest

- manifest は conf の項目の JSON そのもの(ホストが `{target}` の置き換えなどを済ませたもの)。ホストは `type_name`・`name` を足す。種類ごとのキー(`zenoh_config`・`shared_memory` など)はプラグインが読む。
- サーバー(`brokers` の項目)の manifest には、ホストが次も足す(#667)。
  - `system_uuid`: その System の UUID の文字列(§16.2)。
  - `conf_dir`: conf のファイルの親ディレクトリの絶対パス。conf を使わずに System を作ったときと、conf に `conf_dir` を書いたときは足さない。ホストはプラグインのキーの意味を知らないので、種類ごとのキーにある相対パス(ros2 の `msg_paths` など)は、プラグインが `conf_dir` からの相対として解決する。`http` には足さない(`static_filepaths` はホストが解決する、app-package.md)。
- ホストも読むキー: `name`(§5.3)、`max_frame_bytes`(読み取りの上限、large-data.md §3.5)。プラグインも同じ値を自分の通り道の上限に使ってよい(Zenoh の `transport/link/rx/max_message_size` など)。
- プラグインは知らないキーを無視してよい。

## 6. ホストの共通の処理(Step 1)

### 6.1 サーバー

juiz_core に、C ABI のブローカーのための `BrokerFactory` を 1 つ置く(`juiz_core::cabi::CabiBrokerFactory`)。種類ごとの違いは入口の表だけで、作るのは `CRUDBroker` を持つ `CabiBroker`(`CRUDBrokerRunner` と同じく `CRUDBroker` を持つが、tokio のタスクは使わない)。

- `start` は別のスレッドで `server_start` を呼び、戻ったら名前を直して(`0.0.0.0`・`::` はホストでも `127.0.0.1` に直す)起動済みにする。失敗したら `set_start_failed` に理由を入れ、`wait_until_started` が待たずにその理由を返す。`stop`(と `Drop`)は `server_stop` を呼ぶ。
- `handle` の中身: 読み口からフレームを読む → `IncomingFrame::into_capsule_map` → `localize_request`(§6.3)→ `CRUDBroker::dispatcher()` の `on_capsule_map_request`(ロックは名前と dispatcher を取り出す間だけ、#356)→ `OutgoingFrame::response` か `OutgoingFrame::error` → `sender->send`。今の Zenoh の `respond` と同じ流れ。

### 6.2 クライアント

juiz_core に、C ABI のブローカーのための `CRUDBrokerProxy` の実装を 1 つ置く(`CabiBrokerProxy`)。今の Zenoh の `ZenohBrokerProxy::crud_request` と同じく、`method_name`・`class_name`・`function_name`・`accessed_broker_name` を param に入れ、id を振って `OutgoingFrame::request` を作り、`client_request` で送り、応答を読んで `into_capsule_ptr` にする。`CRUDBrokerProxyAdapter` で包むので、`BrokerProxy` の各メソッドは今の qmp・Zenoh と同じになる。

- `topic_push_shared`(IPC の共有メモリの Topic、large-data.md §6)は使えない(既定の実装のエラーのまま)。

### 6.3 自分宛ての ID の書き換え

今 qmp・Zenoh・IPC がそれぞれ持っている `localize_request` を、`type_name` を引数に取る 1 つの関数にしてホストに置く(`juiz_core::brokers::localize_request`。qmp・Zenoh・IPC を載せ替えるのはそれぞれの Step で)。中身は今の Zenoh のものと同じ(`accessed_broker_name` が無ければ自分の名前、`identifier` を `localize_identifier` で 2 回、`accessed_broker_id`・`accessed_broker_type`・`accessed_broker_name` を入れる)。プラグインは書き換えをしない。

### 6.4 種類の決まり方

ホストは、ある `type_name` のブローカーを次の順で探し、最初に見つかったものを使う。

1. conf の `plugins.broker_factories` で読み込んだプラグイン(C ABI でも Rust ABI でも、§11)
2. 組み込み(`register_builtin_broker_factory`。#640 までは feature の Zenoh、#662 までは juiz_app の qmp も。C ABI のブローカーを rlib としてリンクしたものは `register_builtin_cabi_broker(<クレート>::broker_factory_cabi)` で登録する)
3. 置き場所(§10)にあるもの

- 1 が 2 より先なのは今と同じ(conf でプラグインを書いたら組み込みより優先する、builtin_broker_factories.rs)。
- 3 は、conf の `brokers`・`broker_proxies`・`mastersystem.broker_type`、または ID の頭(`zenoh://…`)で、1・2 に無い種類が要るようになったときにだけ見る(System を作るときに置き場所のすべてを読み込みはしない)。一度読み込んだら、その System の種類として登録する。
- どこにも無ければ、`BrokerFactoryNotFound` 系のエラーに次の案内を付ける(今の `broker_factory_hint` を置き換える、Step 3)。
  - §10.3 の名前の表にある種類: `The broker type 'zenoh' is not installed. Install it with 'juiz broker install zenoh'.`
  - qmp も #662 から上の表の種類の文になる(#661 から #662 までは `The qmp broker is not built into this juiz or installed. Install it with 'juiz broker install qmp', or build juiz with the feature `qmp-broker` (on by default).`、§15 の qmp の Step 2・3)
  - 無い種類: `The broker type '<名前>' is not built in or installed. Load its plugin with plugins.broker_factories in the conf, or install it with 'juiz broker install <名前> --from <URL>'.`

## 7. エラーと panic

### 7.1 エラーコード

入口の関数とホストの用意する関数の戻り値。`juiz_sdk.h` の既存のコード(-101〜-1104。C++ の -10xx・Zig の -11xx を含む)と rust-plugin-abi.md の -8xx と重ならないよう、-12xx を使う。

| 値 | 名前 | 意味 | エラー文 |
|---|---|---|---|
| `0` | `JUIZ_OK` | 成功 | 書かない |
| `-1201` | `JUIZ_BROKER_ERROR` | プラグインの失敗(待ち受け・接続・送信に失敗した、manifest が合わない) | 何に失敗したか |
| `-1202` | `JUIZ_BROKER_PANIC` | 入口の中で panic した | `panicked: <payload>`(rust-plugin-abi.md §6.1 と同じ) |
| `-1203` | `JUIZ_BROKER_FRAME_ERROR` | フレームが読めない・書けない(§5.3 の `handle`、上限を超える) | 何が合わないか |
| `-1204` | `JUIZ_BROKER_HOST_REFUSED` | ホストの `write_to`・`receive`・`handle` が負の値を返した | 書かない(ホストは理由を知っている) |
| `-1205` | `JUIZ_BROKER_NULL_ARGUMENT` | 必要なポインタが null だった | 書かない |
| `-1206` | `JUIZ_BROKER_TIMEOUT` | 待ち時間のうちに応答が来なかった | 待った時間 |
| `-1207` | `JUIZ_BROKER_UNAVAILABLE` | 相手につながらない・接続が切れた | 相手の住所と理由 |
| `-1208` | `JUIZ_BROKER_SEND_FAILED` | プラグインの `write`・`send`・`read` が負の値を返した(ホストが返す) | 書かない |
| `-1209` | `JUIZ_BROKER_ADDR_IN_USE` | `server_start` で、待ち受けるポートが使用中だった(§5.3、#660 で足した) | 住所と理由 |

- 戻り値が負のとき、プラグインは `error` の sink(`info` では `out`)に高々 1 回エラー文を書く。書かなくてもよい。
- ホストは、プラグインの `JUIZ_BROKER_HOST_REFUSED` を受けたら、自分が断った理由(フレームが読めない、上限を超えるなど)をエラーの文にする。
- 知らない負の値は、ホストはそのままエラーの文に数字を入れる。
- ホストは、クライアントのエラーを今のプロキシのエラーと同じ道筋で呼び出し元に返す。文は `<type_name>://<name>: <エラー文>`(今の Zenoh と同じ形)にする。`JUIZ_BROKER_TIMEOUT` は `no response within <ms> ms` を含める(今の文を保つ)。

### 7.2 panic

- グルーは入口の関数(`info`・`init`・`server_start`・`server_stop`・`client_connect`・`client_request`・`client_close`)と、プラグインが用意する読み口・書き口・送り先の関数の中身をすべて `catch_unwind` で囲む(rust-plugin-abi.md §6.2 と同じ理由)。`server_stop`・`client_close` は戻り値を持たないので、panic したらログに出して握りつぶす。
- ホストは自分の用意する関数(`handle`・`write_to`・`receive`・`log`)の中身を `catch_unwind` で囲む。`handle` の中の panic は、エラー応答(`panicked: …`)を送ってから `0` を返す(Process の実行の panic を相手に伝えるため)。送れなければ `JUIZ_BROKER_SEND_FAILED`。
- プラグインが自分で作ったスレッドの panic は、プラグインが扱う。

### 7.3 ホストのエラー

juiz_sdk の `JuizError` に足す(Step 1)。

```rust
#[error("broker plugin ({plugin}) failed in '{symbol}': {message}")]
BrokerPluginCallError { plugin: String, symbol: String, message: String },

#[error("broker plugin ({plugin}) uses broker plugin ABI {plugin_abi}, but this juiz supports ABI {host_abi}. {hint}")]
BrokerPluginAbiVersionError { plugin: String, plugin_abi: u32, host_abi: String, hint: String },

#[error("broker plugin ({plugin}) can not be loaded. {message}")]
BrokerPluginLoadError { plugin: String, message: String },
```

- `plugin` はプラグインのパス、`symbol` は `broker_factory_cabi.<関数名>`(例 `broker_factory_cabi.server_start`)。
- `hint` は rust-plugin-abi.md §6.3 と同じ(新しければ `Update juiz.`、古ければ `Install a newer version of the broker (juiz broker install <名前> --force).`)。
- `BrokerPluginLoadError` は、表の関数が null、`info` が読めない・必須のキーが無い・`abi_version` が表と違う、`init` が失敗した、のとき。

## 8. プラグイン側のグルー(juiz_sdk)

Step 1 で juiz_sdk の `juiz_sdk::broker_cabi` に置く。プラグインを書く人は Rust の trait を実装し、マクロ 1 つで入口を作る。

```rust
use juiz_sdk::broker_cabi::{self, BrokerPlugin, ServerHandle, ClientHandle, ServerHost,
                            FrameSource, FrameReceiver, BrokerError};

struct MyBroker;

impl BrokerPlugin for MyBroker {
    const TYPE_NAME: &'static str = "mytcp";
    const DEFAULT_PORT: Option<u16> = Some(7500);
    type Server = MyServer;
    type Client = MyClient;

    /// 待ち受けを始めて、実際の住所(name)と一緒に返す
    fn start(manifest: serde_json::Value, host: ServerHost) -> Result<(Self::Server, String), BrokerError>;
    fn connect(manifest: serde_json::Value) -> Result<Self::Client, BrokerError>;
}

impl ServerHandle for MyServer {           // Send + Sync
    fn stop(self);                          // 処理中の host.handle(...) が戻るまで待つ
}

impl ClientHandle for MyClient {           // Send + Sync
    fn request(&self, request: FrameSource<'_>, response: FrameReceiver<'_>) -> Result<(), BrokerError>;
}

juiz_sdk::export_broker_plugin!(MyBroker);  // broker_factory_cabi と表・info・init を作る
```

- `ServerHost` は `Clone + Send + Sync`。`host.handle(peer_addr, reader, sender)` の `reader` は `std::io::Read` を実装した値と長さ、`sender` は `FnOnce(FrameSource<'_>) -> Result<(), BrokerError>`。グルーがこれを §4 の C の構造体に包む。
- `FrameSource` は `len()` と `write_to(&mut impl std::io::Write)`。共有メモリへは、確保した領域を指す `&mut [u8]` を `Write` にして渡せばよい(`write_to` は合計 `len()` バイトをちょうど書く)。
- `FrameReceiver::receive(reader: &mut impl std::io::Read, len: Option<u64>)`。Zenoh なら `ZBytes::reader()` をそのまま渡す。
- `BrokerError` は §7.1 のコード(`Error`・`Timeout`・`Unavailable`・`Frame`)と文を持つ。
- グルーは juiz_core に依存しない。フレームを組み立ても読みもしないので、`juiz_sdk::frame` にも依存しない。
- `info` の `build_info` は `juiz_sdk::build_info`、`plugin_name`・`plugin_version` はマクロが `env!("CARGO_PKG_NAME")`・`env!("CARGO_PKG_VERSION")` から入れる。
- ホスト側の C の受け渡し(表を読んで確かめる `BrokerEntry::load`、読み口・書き口を `Read` / `Write` にした `PluginReader` / `PluginWriter`、サーバーの `RunningServer`、クライアントの `Client`、ログの口)は `juiz_core::cabi_host` に置き(0.11 までは `juiz_sdk::broker_cabi::host`、#753 で移した)、juiz_core はその上でフレームの処理だけを書く。同じモジュールに、受け取った要求をそのまま返す `EchoHandler` を置き、System を立てずにプラグインのサーバーとクライアントをつないで確かめられるようにする(ループバック)。juiz_core の broker_suite(brokers/broker_suite、#522)は C ABI のブローカーにもそのまま使う(ホストの共通の処理を通るので)。
- 試験用のブローカーは `brokers/tcp_test_broker`(クレート `juiz_tcp_test_broker`、種類名 `tcptest`、公開しない)。グルーだけで作り、長さ(u64 LE)を前に付けたフレームを TCP で送る。これで broker_suite と C ABI だけの確認(待ち受けの失敗、待ち時間切れ、上限、panic、HTTP の処理の中からの呼び出し、`abi: rust`)を走らせる。

C 以外の言語(C++ など)でブローカーを書くことも、この表の形なら原理上はできる。ヘッダ(`juiz_broker.h`)を配るのは今回はしない(§13)。

## 9. ABI の版

### 9.1 版を上げるとき

rust-plugin-abi.md §9.1 と同じ。上げる: 表の既存の項目の並び・型・意味、§4 の構造体、§5 の必須の規則、エラーコードの意味を変える。上げない: 表・構造体の後ろに項目を足す(`struct_size`)、`info` に任意のキーを足す、エラーコードを足す。

### 9.2 ホストの検査

- ホストは自分が読めるブローカーの ABI の版の集合を持つ。最初は `{1}`。
- 読み込むとき、表の `abi_version` が集合に無ければ `BrokerPluginAbiVersionError` にする。`info` の `abi_version` が表と違えば `BrokerPluginLoadError`。
- rustc・juiz_sdk の版は比べない。`build_info` をログ(debug)に出す。
- `juiz broker install`・`juiz broker list`・`juiz pack` は、プラグインを読み込まずに §9.3 の印で版を知る。

### 9.3 ファイルの中の印

- 表の `abi_marker` は `"juiz_broker_abi=<版>;"` の C 文字列で、表から参照されるのでリンカに消されない。rust-plugin-abi.md §9.3 の `juiz_rust_abi=` と同じやり方で、ファイルのバイト列から探す。別ターゲットのバイナリでも読める。

## 10. 置き場所と `juiz broker` コマンド(Step 3)

### 10.1 置き場所

```text
~/.juiz/brokers/                       JUIZ_BROKER_HOME で変えられる(Windows は %USERPROFILE%\.juiz\brokers)
  zenoh/                               種類名(= info の type_name)
    0.1.0/                             プラグインの版
      juiz-broker.json
      lib/libjuiz_zenoh_broker.so      (macOS は .dylib、Windows は juiz_zenoh_broker.dll)
      LICENSE-MIT, LICENSE-APACHE, …
    0.2.0/
      …
```

`juiz-broker.json`(アーカイブに入れる。`juiz broker install` は照合し、読み込みはこれでライブラリを探す):

```json
{
  "format": 1,
  "type_name": "zenoh",
  "plugin_name": "juiz_zenoh_broker",
  "version": "0.1.0",
  "abi_version": 1,
  "target": "x86_64-unknown-linux-gnu",
  "library": "lib/libjuiz_zenoh_broker.so"
}
```

- `type_name`・`version` はディレクトリの名前と同じでなければならない。違うディレクトリは読み込みで無視し、`juiz broker list` で `invalid` と出す。
- 読み込むときに使う版: その種類のディレクトリの中で、`abi_version` がホストの集合にあり、`target` がホストのターゲットと同じものの、semver でいちばん新しいもの。
- 版を固定したいときは、conf の `plugins.broker_factories` にそのライブラリの `path` を書く(§6.4 の 1)。`juiz broker path zenoh --version 0.1.0` で場所がわかる。
- ターゲット名は `juiz sdk install` の 5 種(`x86_64-unknown-linux-gnu`・`aarch64-unknown-linux-gnu`・`x86_64-apple-darwin`・`aarch64-apple-darwin`・`x86_64-pc-windows-msvc`)。

### 10.2 アーカイブ

- 名前: `juiz_broker-<type_name>-<版>-abi<ABI の版>-<ターゲット>.tar.gz`(Windows は `.zip`)。中身は §10.1 の `<版>/` の下と同じ並び(先頭にディレクトリを置かない)。
- 隣に `<アーカイブ名>.sha256`(`sha256sum` の形、`<16 進> <ファイル名>`)を置く。
- 置く先は GitHub Releases の `v<版>` のリリース(Step 4 で juiz_zenoh_broker の公開ワークフローに入れる)。

### 10.3 名前の表

juiz は、種類名から取得先のリポジトリへの小さな表を持つ。

| 名前 | 取得先 |
|---|---|
| `zenoh` | `https://github.com/OpenJUIZ/juiz_zenoh_broker` |
| `qmp` | `https://github.com/OpenJUIZ/juiz_qmp_broker`(#661。#662 で juiz の組み込みを外した) |
| `ros2` | `https://github.com/OpenJUIZ/juiz_ros2_broker`(#668、ros2-broker.md) |

表に無い種類は `--from` で入れる。第三者のブローカーの登録先(表を外に置くか)は後で決める(§13)。

### 10.4 コマンド

```text
juiz broker install <名前> [--version <版>] [--from <URL|file://パス>] [--force]
juiz broker list
juiz broker path <名前> [--version <版>]
juiz broker remove <名前> [--version <版>]
```

**install**

1. 取得するアーカイブを決める。
   - `--from` があれば、その URL・ファイルのアーカイブ。`https://` なら `<URL>.sha256` が無ければエラー。`file://` は `.sha256` があれば照合し、無ければ警告を出して続ける。
   - `--version` があれば、名前の表のリポジトリの `releases/download/v<版>/` から、ホストの集合の ABI の版を大きい順に試し、最初に見つかった `abi<N>` のアーカイブ。
   - どちらも無ければ、GitHub の REST API(`GET /repos/<owner>/<repo>/releases`、`GITHUB_TOKEN` があれば付ける)でリリースを新しい順に見て、下書き・プレリリースでなく、ホストのターゲットとホストの集合の ABI の版のアーカイブを持つ最初のもの。ABI の版が合わない新しいリリースを飛ばしたら、`note: juiz_zenoh_broker 0.3.0 needs broker ABI 2; this juiz supports ABI 1. Installing 0.2.1.` を出す。
   - 取得元の頭は `JUIZ_BROKER_BASE_URL` で変えられる(`file://<ディレクトリ>` なら `<ディレクトリ>/v<版>/<アーカイブ>`、版を省いたときは `v*` のディレクトリを API の代わりに見る。テスト用)。
2. `.sha256` と照合する。違えばエラーにして何も残さない。
3. 置き場所の中の一時ディレクトリに展開し、`juiz-broker.json` を確かめる(`type_name` が `<名前>` と同じ、`abi_version` がホストの集合にある、`target` がホストと同じ、`library` があり、その中に `juiz_broker_abi=<abi_version>;` の印がある)。合わなければエラー。
4. `<名前>/<版>/` へ名前を変えて移す。すでにあれば `already installed (use --force to install it again)` と出して何もしない。`--force` なら入れ替える。
5. `installed zenoh broker 0.1.0 (juiz_zenoh_broker, broker ABI 1) to <パス>` と、使い方の 1 行(`Use it with 'type_name: zenoh' in the conf, or IDs like zenoh://<host>:<port>/…`)を出す。

**list** は、組み込みの種類(`http`・`ipc`。#662 までは `qmp`、#640 までは feature の `zenoh` も。`builtin` と出す)と置き場所の全部を並べる。置き場所のものは版・ABI の版・使われるか(`used` / `older` / `ABI 2 is not supported by this juiz` / `invalid`)を出す。

**path** は、その種類で読み込みに使われる版(§10.1)のディレクトリを出す。`--version` ならその版。無ければエラー(終了コード 1)。

**remove** は、`--version` があればその版を、無ければその種類の全部の版を消し、消したディレクトリを出す。

## 11. Rust ABI のブローカーとの並存

- ホストは `plugins.broker_factories` の各プラグインについて、まず `broker_factory_cabi` を探す。あれば C ABI で読み、`broker_factory_build_info` の検査(#450)はしない。
- 無ければ今の Rust ABI の `broker_factory` / `broker_proxy_factory` を、今の検査付きで読む。
- conf のプラグインの項目に `abi: rust` を書くと、`broker_factory_cabi` があっても Rust ABI で読む。`abi: c`(または書かない)は上の既定、それ以外の値は `InvalidSettingError`(rust-plugin-abi.md §11 と同じ)。
- 置き場所(§10)からは C ABI だけを読む。
- 組み込みの HTTP・IPC は今までどおり juiz_core の中の Rust のまま。C ABI にするかは後で決める(§13)。qmp は #660 で C ABI に載せ替えた(§15)。Rust ABI の入口を持たないので、`abi: rust` では読めない。
- Rust ABI のブローカーの読み込みをいつやめるかは後で決める(別 issue)。

## 12. .juizapp への同梱

- C ABI のブローカーのプラグインは、今のブローカーのプラグインと同じく `plugins/<target>/` に置き、entry の conf の `plugins.broker_factories` に `path`(`{target}` を含む)で書く。
- `juiz pack` の段 6(app-package.md §6.3)は、`broker_factories` のプラグインの印を見て分ける。`juiz_broker_abi=<版>;` があれば C ABI のブローカーで、rustc・juiz_sdk の検査をしない(Rust ABI のプラグインとして数えない)。版を manifest の `broker_abi` に書く(すべて同じでなければエラー)。印が無ければ今までどおり Rust ABI。
- `juiz run` の段 6(app-package.md §9)は、`broker_abi` があればホストがその版を読めるかを確かめ、読めなければ `<name> <ver> contains broker plugins with broker ABI <n>, but this juiz supports ABI <版の並び>. Update juiz.` で止める。
- パッケージに同梱せず、置き場所のものを使ってもらうこともできる(conf の `type_name: zenoh` だけを書く)。そのとき受け取った人の juiz に無ければ、§6.4 の案内(`juiz broker install zenoh`)が出る。
- 実装は Step 3(#638)でする。

## 13. 範囲外(後で決めること)

- IPC・HTTP を C ABI のプラグインに移すか。今回は組み込みのまま(qmp は #659 で juiz の外に出す。§15)
- サーバーから相手へ一方的に送る形(Topic の put / subscribe など)。今は要求・応答だけ。入れるときは表の後ろに項目を足す(版は上げない、§9.1)。(#665 で変更)juiz の外のミドルウェアと Topic をやり取りする口は §16 で足した。juiz 同士の Topic の push を一方的に送る形にすることは、まだ範囲外
- 第三者のブローカーの登録先(名前の表を juiz の外に置くか、§10.3)
- C・C++ 向けのヘッダ `juiz_broker.h` を配ること
- プラグインのブローカーに、受け手の最終的な領域を共有メモリのまま使わせること(受け手での写しを無くす。zenoh-broker.md §11.5 の残りの時間)。画像のカプセルが共有メモリを指せる必要があり、ここではしない
- 実行中にプラグインを外すこと(外さない前提。`Arc<Library>` をプロセスが終わるまで持つ)
- Rust ABI のブローカーの読み込みをやめる版(§11)

## 14. Step との対応

| Step | issue | この文書の節 |
|---|---|---|
| 0 仕様書 | #635 | 全体、rust-plugin-abi.md §12・§13 |
| 1 ホストと juiz_sdk のグルー | #636 | §3〜§9、§11。試験用の小さなブローカー(TCP など)で broker_suite を通す |
| 2 Zenoh を C ABI に載せ替え | #637 | §5.1・§5.2 の共有メモリでの使い方。broker_suite と共有メモリのテスト。完了の条件は zenoh-broker.md §11.5 のベンチ(720p・4K、TCP と共有メモリ)との差が誤差の範囲であること |
| 3 `juiz broker` と置き場所 | #638 | §6.4、§10、§12 |
| 4 juiz_zenoh_broker へ移す | #639 | §10.2 のアーカイブと公開ワークフロー、§15 |
| 5 juiz から Zenoh を外す | #640 | §6.4 の案内、zenoh-broker.md §8 |
| 6 サイト | site#127 | `juiz broker` のガイド、ブローカーの作り方(§8) |
| 7 リリース | #641 | |
| ROS 2 ブローカー Step 0・2(Topic の口) | #665・#667 | §16 |
| ROS 2 ブローカー Step 8(Process の口) | #673 | §17 |

qmp を juiz の外に出す計画(親 #659)の Step。

| Step | issue | この文書の節 |
|---|---|---|
| 1 qmp を C ABI に載せ替え | #660 | §5.3 の `JUIZ_BROKER_ADDR_IN_USE`、§7.1、§11、§15 |
| 2 juiz_qmp_broker へ移す | #661 | §10.3 の名前の表 |
| 3 juiz から qmp を外す | #662 | §6.4 の案内、§15 |
| 4 サイト | site#130 | |
| 5 リリース | #663 | |

## 15. 計画から変えたこと・細かく決めたこと

qmp の Step 3(#662、juiz から qmp を外す、親 #659)で決めたこと:

- **juiz から qmp の組み込みを全部外した。** `brokers/qmp_broker`、juiz_app・juiz_py の feature `qmp-broker` と `main_with_args` の組み込みの登録、ワークスペースの `juiz_qmp_broker`、juiz_core の dev-dependency とベンチ(`bench::image_transfer`)の qmp、publish.yml の juiz_qmp_broker(公開クレートは 9 個に)と qmp-plugin-alone のビルド、`scripts/test.sh` の同じビルドを消した。`juiz broker list` の builtin は `http`・`ipc` だけになる。qmp のベンチは OpenJUIZ/juiz_qmp_broker の `bench::image_transfer` で測る(Step 2)。
- **案内の文(§6.4)は qmp も名前の表から出す。** `The broker type 'qmp' is not installed. Install it with 'juiz broker install qmp'.`(`INSTALLABLE_BROKER_TYPES` の種類の文)。
- **名前の解決(naming.md §7.3)の順はそのまま、つなげる種類で絞る。** `LOCAL_ORDER`(ipc → zenoh → qmp → http)と `REMOTE_ORDER`(zenoh → qmp → http)は変えず、`juiz_app::name::app_kinds` に入っている種類だけを見る。qmp は Zenoh と同じく、置き場所で `used` の版があるときだけ入る。入れていない人の別の機械への既定の経路は http になる。種類を指定した(`?type=qmp`、`--depend <名前>=qmp`)のにこの juiz がつなげないときは、`this juiz can not connect to a qmp broker. Install it with 'juiz broker install qmp'.` と出す(zenoh も同じ)。
- **qmp の問い合わせ(`system/profile`)は置き場所の qmp で続ける。** 名前の死活の確かめ(naming.md §6)、`juiz run` の事前確認(app-package.md §15.2)、`--depend` の相手の確かめは、`juiz_core::cabi::fetch_installed_profile_blocking("qmp", …)` で置き場所の qmp を読んで問い合わせる。入れていなければ、名前の確かめは「問い合わせられない種類」(§6 の 1、pid で確かめる)、事前確認は「juiz の応答が無い」として扱う。
- **ポートの扱い(`port_policy`、app-package.md §16)の対象に qmp を残す。** 置き場所の qmp は使用中を `JUIZ_BROKER_ADDR_IN_USE` で返すので(Step 1)、ホストが今までどおり `port_fallback`・`adopt_master` で取り直す。`PORT_POLICY_BROKER_TYPES` は http・qmp のまま。
- **.juizapp の `depends` で qmp を選んだときに、つなぎ返し用の `qmp0` を足す処理(`ensure_brokers`)は残す。** qmp を入れていなければ、その `qmp0` を作るところで上の案内の文のエラーになる。
- **#450 のテスト(juiz_app の `broker_plugin_features`)は消した。** 別にビルドした cdylib を `plugins.broker_factories` で読む確かめは、`plugin_path`(tcptest のプラグインを conf の隣から読む)に任せる。juiz の cli のテストで qmp を使っていたところは、試験用の tcptest に替えた(`transformations_cross_system` の例 A、`plugin_path`)か、qmp を立てない形にした(`package::run_finds_base_in_name_list`。つなぎ返しのブローカーを足すことは depends.rs の単体テストで見る)。
- **OpenJUIZ/juiz_qmp_broker の `JUIZ_NO_BUILTIN_QMP=1`(Step 2)は、juiz の rev をこの Step の後に上げるときに消す。**
- **リリースノートに書くこと(#663):** 「qmp(QUIC)ブローカーは juiz(cargo の juiz_app、pip の juiz-cli)に組み込まなくなった。使うときは `juiz broker install qmp` で入れる(OpenJUIZ/juiz_qmp_broker、0.5.0 から)。conf と `qmp://` の書き方は同じ。入れていなければ、別の機械への名前の解決の既定の経路は http になる。conf の `plugins.broker_factories.qmp_broker` で juiz の中のプラグインを読んでいた人は、`juiz broker install qmp` に替える(パスで読むならライブラリの名前は `juiz_qmp_broker`)。crates.io の juiz_qmp_broker と juiz_app の feature `qmp-broker` は 0.4.x で終わり」。

qmp の Step 2(#661、OpenJUIZ/juiz_qmp_broker へ移す、親 #659)で決めたこと:

- **作りは Zenoh の Step 4(#639)と同じ。** OpenJUIZ/juiz_qmp_broker は crates.io に出さず、§10.2 のアーカイブだけを配る。juiz_sdk・テストの juiz_core・juiz_broker_suite は juiz の git の依存(同じ `rev`、`juiz-rev.txt`)。scripts(`build-juiz.sh`・`test.sh`・`package.sh`・`check-install.sh`)・`ci.yml`・`release.yml`(5 つのターゲット、`v<版>` のタグで Releases)も同じ形。
- **ライブラリの名前を `juiz_qmp_broker` にした**(`libjuiz_qmp_broker.so`、§10.1 の並び)。juiz の中の `brokers/qmp_broker` は `qmp_broker` のままで、Step 3(#662)で消す。conf の `plugins.broker_factories` でパスを書いて読むときの名前は `juiz_qmp_broker` になる。
- **版は 0.5.0 から。** crates.io の juiz_qmp_broker は 0.4.0(Rust ABI のもの)まで出ているので、同じ番号にならないようにした。以後は juiz の版とそろえない。
- **§10.3 の名前の表に `qmp` を足した。** juiz にはまだ qmp が組み込まれている(feature `qmp-broker`、既定オン)ので、`juiz broker install qmp` で入れても組み込みが先に使われ、`juiz broker list` は `not used (builtin)` と出す(§6.4 の順のまま)。§6.4 の qmp の案内の文には `juiz broker install qmp` を足し、feature の案内も残した(#662 で install だけにする)。
- **新しいリポジトリの `check-install.sh` の相手の juiz は qmp の組み込みなしでビルドする**(`JUIZ_NO_BUILTIN_QMP=1 scripts/build-juiz.sh`、juiz_app の既定の feature から `qmp-broker` だけを抜く)。組み込みがあると置き場所の qmp が使われず、入れたものを確かめられないため。#662 の後は要らなくなる。
- **テストは juiz の `brokers/qmp_broker/tests` を移した**(1 本のバイナリ `tests/broker`、`qmp_port_fallback_test.rs` は `port_fallback` として中へ)。juiz コマンドに組み込んだ qmp を相手にする `builtin_between_processes` は、このリポジトリのコードでなく juiz の中の qmp を試すことになるので移さなかった。切断のテスト(#276)は、相手のサーバーにこのリポジトリのプラグインを読ませ、クライアントも juiz の CLI でなくテストの中のこのリポジトリのクライアントにした。juiz_core の `bench::image_transfer` の qmp と同じ形のベンチを `bench::image_transfer` に置いた(#662 で juiz から qmp を外しても測れるように)。
- juiz の中の `brokers/qmp_broker` とそのテストは #662 まで残す(juiz_app に組み込んでいるため)。

qmp の Step 1(#660、qmp を C ABI に載せ替え、親 #659)で決めたこと:

- **qmp は juiz_sdk のグルーだけで作り直した。** `brokers/qmp_broker` は juiz_core に依存しない(テストを除く)。サーバー `src/server.rs`、クライアント `src/client.rs`。`localize_request`・起動済みにすること・名前の付け直し・id の照合・エラー応答はホストの共通の処理(§6)に任せた。QUIC のストリームの終わりがフレームの終わりなので、長さは付けない(読み口の `len` はわからない)。非同期の処理はブローカーが自分で持つ tokio のランタイムでする(サーバーに 1 つ、クライアントは今までどおり BrokerProxy ごとに 1 つ)。
- **組み込みは `register_builtin_cabi_broker(qmp_broker::broker_entry)`。** juiz_app の feature `qmp-broker` はそのまま(既定オン)で、`default-features = false` でリンクして `broker_factory_cabi` を置かない(Zenoh と同じ、§15 の Step 2)。ワークスペースの `juiz_qmp_broker` に `default-features = false` を付けた。cdylib(`libqmp_broker.so`)は feature `plugin`(既定オン)で `broker_factory_cabi` を持つので、conf の `plugins.broker_factories.qmp_broker` でパスを書いて読む使い方は今までどおりできる(C ABI で読む)。Rust ABI の入口(`broker_factory`・`broker_proxy_factory`・`broker_factory_build_info`)は置かない。`abi: rust` では読めず、rustc・juiz_sdk の版をそろえる必要も無くなった。
- **ポートが使用中のときの扱い(`port_fallback`・`adopt_master`、app-package.md §16)はホストに置いた。** juiz_sdk に同じ規則を置くと、相手を親にする `reserve_master_broker` が `CRUDBroker` を持つホストにしかできないため。プラグインは使用中を `JUIZ_BROKER_ADDR_IN_USE` で知らせるだけで、ホスト(`juiz_core::cabi`)が `bind_with_policy` で番号を変えて `server_start` を呼び直す(§5.3)。エラーコードを足すだけなので ABI の版は上げない(§9.1)。tcptest・Zenoh のように返さないブローカーの動きは変わらない。文は今までの qmp と同じ(`port 5066 for the qmp broker is in use (by a juiz) …`、`warning: port … is in use; the qmp broker uses …`)。使用中以外の待ち受けの失敗の文だけは `broker plugin (builtin) failed in 'broker_factory_cabi.server_start': can not listen on <住所>. <理由>` になった(今までは `cannot start the qmp broker on …`)。
- **相手が juiz かの確かめ(app-package.md §16.3)と `juiz run` の事前確認(§15.2)・名前の解決の qmp の問い合わせは `juiz_core::cabi::fetch_profile_blocking` にした。** 種類によらず、そのブローカーのクライアントで `system/profile` を読む。juiz_app は qmp の入口を渡して呼ぶ(`fetch_profile_blocking_from_entry_fn(qmp_broker::broker_entry, …)`)。Step 3(#662)で qmp を外すときは、置き場所の表を渡す形にする。
- **サーバーは同じ接続の中の要求も並行に処理するようにした。** 今までは 1 つの接続のストリームを 1 つずつ処理していた(同じ BrokerProxy から同時に呼ぶと待たされた)。§5.3 の「`handle` を同時にいくつ呼んでもよい」に合わせた。`server_stop` は新しいストリームを渡すのをやめ、処理中の `handle` がすべて戻ってから endpoint を閉じる。
- **応答の待ち時間(`timeout_ms`)は入れていない。** 今までの qmp も待ち時間を持たず、接続のアイドルタイムアウト(既定 30 秒)で切れていた。
- **#450 のテスト(`qmp-plugin-alone`、juiz_app の `broker_plugin_features`)は残した。** juiz_core の feature の違いの確かめとしては意味が無くなったが、`-p juiz_qmp_broker` だけで別にビルドした cdylib を `plugins.broker_factories.qmp_broker` で読み、組み込みより優先して使えることの確かめとして使う。これで juiz の中に Rust ABI のブローカーは無くなり、Rust ABI のブローカーのプラグインを読めることを確かめるテストも無くなった(tcptest の cabi.rs は `abi: rust` で読めないことだけを見る)。Rust ABI のブローカーの読み込みをやめるかは §11 のとおり別に決める。
- ベンチ(juiz_core の `bench::image_transfer` の qmp、720p・1080p・4K)は載せ替えの前後で揺れの範囲だった(PR に数字)。

Step 5(#640、juiz から Zenoh を外す)で決めたこと:

- **juiz から Zenoh の組み込みを全部外した。** juiz_app・juiz_py の feature `zenoh-broker`、`brokers/zenoh_broker`、`scripts/test-zenoh.sh`、`test-linux.yml` の zenoh ジョブ、publish.yml の juiz_zenoh_broker、wheel の `--features zenoh-broker` とスモークテストの zenoh を消した(zenoh-broker.md §16)。§6.4 の案内の文は変えない。cli のテスト `zenoh::` は案内の 2 つ(conf の `brokers`、`-s zenoh://…`)だけを、feature の条件なしで走らせる。
- **juiz コマンドの名前の解決(naming.md)は、置き場所に入れた種類にもつなげる。** 今までは feature `zenoh-broker` のときに `zenoh` をつなげる種類に足していた。代わりに、置き場所で `used` の版がある種類を足す(`juiz_app::name::app_kinds`)。問い合わせ(`system/profile`)の手段は無いので、§6 の 1(pid)で確かめる種類のままにする(naming.md §6)。
- **ブローカー共通のスイートと tcp_test_broker は juiz に残す。** juiz_zenoh_broker が git の依存で使うため(Step 4)。suite の `RemoteBroker` の Zenoh 向けのポートのずらし(200)もそのまま。
- **リリースノートに書くこと(#641):** 「Zenoh ブローカーは juiz(cargo の juiz_app、pip の juiz-cli)に組み込まなくなった。使うときは `juiz broker install zenoh` で入れる(OpenJUIZ/juiz_zenoh_broker、0.4.0 から)。conf と `zenoh://` の書き方は同じ。crates.io の juiz_zenoh_broker は 0.3.7 で終わり」。

Step 4(#639、juiz_zenoh_broker へ移す)で決めたこと:

- **OpenJUIZ/juiz_zenoh_broker は crates.io に出さない。** 配るのは §10.2 のアーカイブだけ。juiz_sdk・テストの juiz_core・juiz_broker_suite は juiz の git の依存(同じ `rev`)にする。crates.io の juiz_sdk と git の juiz_core を混ぜると juiz_sdk が 2 つになり、テストで入口の型が合わなくなるため。juiz の版を上げて使うときは `rev` を上げる。
- **broker_suite は公開しない。** git の依存で使う。例のプラグインと juiz コマンドの置き場所は、環境変数 `JUIZ_BROKER_SUITE_TARGET_DIR` で渡す(無ければ今までどおりワークスペースの `target/debug`)。juiz_zenoh_broker の `scripts/test.sh` は、`juiz-rev.txt` の rev の juiz を取ってきて、自分と同じ `target/debug` に juiz コマンドと例のプラグインをビルドする。
- **ライブラリの名前を `juiz_zenoh_broker` にした**(`libjuiz_zenoh_broker.so`、§10.1 の並び)。juiz の中の `brokers/zenoh_broker` は `zenoh_broker` のままで、Step 5(#640)で消す。conf の `plugins.broker_factories` でパスを書いて読むときの名前は `juiz_zenoh_broker` になる。
- **版は 0.4.0 から。** juiz の中で出していた juiz_zenoh_broker(crates.io の 0.3.7 まで)の続きの番号にして、古い版と同じ番号にならないようにした。以後は juiz の版とそろえない。
- **公開は `v<版>` のタグ。** release.yml が 5 つのターゲットでビルドし、アーカイブを作り、`juiz-rev.txt` の juiz で `juiz broker install --from` して、conf に `type_name: zenoh` を書いた juiz と `juiz -s zenoh://…` で Process を呼べることを確かめてから、Releases に置く。ABI の版はライブラリの中の印から読んでアーカイブの名前に入れる。

Step 3(#638、`juiz broker` と置き場所)で決めたこと:

- **置き場所から読むのは、その種類のファクトリが要るところ 3 か所。** System がブローカー・ブローカープロキシを作るとき(conf の `brokers`・`broker_proxies`。サーバーとクライアントの両方のファクトリを System に登録する)、`CoreWorker::broker_proxy`(ID の頭 `tcptest://…`、`-s` など)、`SystemStore::create_broker_proxy`(副系・主系)。後の 2 つは System を持たないので、ブローカープロキシのファクトリだけを作って使う(`juiz_core::cabi::cabi_broker_proxy_factory`)。読み込んだ表はライブラリのパスごとにプロセスで 1 つ持ち、2 回目からはそれを使う(`juiz_core::installed`)。
- **conf に書いた種類を System を作る前に全部読み込むことはしない。** 上の 3 か所で無いとわかったときにだけ見るので、組み込み・conf のプラグインがあれば置き場所は読まない(§6.4 の順のまま)。
- **ホストのターゲットは juiz をビルドした target triple(`juiz_core::HOST_TARGET`)。** `juiz-broker.json` の `target` と比べる。アーカイブの拡張子は Windows のターゲットなら `.zip`。
- **置き場所の版のディレクトリが使えない理由は 4 つに分けて `juiz broker list` に出す。** `used`・`older`・`ABI <n> is not supported by this juiz`・`invalid (<理由>)`(`juiz-broker.json` が無い・壊れている、名前・版がディレクトリと違う、`built for <別のターゲット>`、ライブラリが無い)。組み込みと同じ名前の種類が置き場所にあれば、組み込みが先に使われるので `not used (builtin)` と出す。
- **種類の名前は英数字と `_`・`-` だけ。** 置き場所のディレクトリの名前になるので、区切りや `..` を入れさせない。`juiz-broker.json` の `library` も版のディレクトリの中の相対パスだけ。
- **`--from` はパスも受ける。** `file://` も `https://` も付いていなければローカルのファイルとして `file://` に直す。
- **`--version` のときの有無は `.sha256` で見る。** https ではアーカイブを落とさずに有無を知るため。
- **案内の文(§6.4)は zenoh だけ名前の表から出す。** qmp は juiz_app の feature(既定でオン)で組み込む種類なので、今までどおり feature の案内にした。Step 5(#640)で Zenoh を juiz_app の feature から外すまでは、feature `zenoh-broker` 付きの juiz では組み込みの Zenoh が使われる。
- **`.juizapp` では C ABI のブローカーを Rust のプラグインに数えない。** `languages` に `rust` を入れず、`rust.juiz_sdk` なども書かない。manifest の一番上の `broker_abi` に版を書く(app-package.md §4.1・§6.3 の 6)。`juiz run`・`juiz install` は段 6 で、Rust のプラグインが無くても `broker_abi` を見る。

Step 2(#637、Zenoh の載せ替え)で決めたこと:

- **入口の表を `#[no_mangle]` なしで作るマクロ `define_broker_entry!` を足した。** `export_broker_plugin!` は中でこれを使い、`broker_factory_cabi` から呼ぶ。組み込み用のクレート(juiz_app に rlib としてリンクする Zenoh など)は `define_broker_entry!(T, pub fn broker_entry)` で作った関数を `register_builtin_cabi_broker` に渡し、`broker_factory_cabi` は feature(`plugin`)のときだけ置く。C ABI のブローカーを 2 つ以上 juiz に組み込んでもリンクで名前がぶつからない。
- **Zenoh は Rust ABI の入口を並べて置かない。** §3.1 では移行のあいだ並べてよいとしたが、置くと juiz_core に依存し続けることになるので外した。`abi: rust` で Zenoh は読めない。
- ベンチ(TCP・共有メモリ、720p・4K)は載せ替えの前後で揺れの範囲だった(zenoh-broker.md §15)。

Step 1(#636)の実装で決めたこと:

- **ホスト側の C の受け渡しも juiz_sdk に置いた。** §8 では `juiz_sdk::broker_cabi::host` を試験用の道具としていたが、juiz_core のホストもこれを使う。unsafe な受け渡しを 1 か所にまとめ、グルーと同じクレートで両側を試せるようにするため。juiz_core に残るのはフレームの処理・`localize_request`・`CRUDBroker` への振り分けだけ。(0.12.0 で `juiz_core::cabi_host` に移した。juiz_sdk にはプラグインの作者が使うものだけを置くため、#753。グルーの試験もそちらにある)
- **サーバーは `CRUDBrokerRunner` でなく `CabiBroker`。** `CRUDBrokerRunner` は種類名が `&'static str`・起動の関数が `Copy` の関数で、読み込んだ表を持てないため(§6.1)。
- **id 0 のエラー応答はその文のエラーにする。** 上限を超えて読まなかった要求には id がわからないため(§5.3)。
- 今の System は同じ種類のブローカーを 1 つしか持たない(conf の `brokers` に同じ種類を 2 つ書くと後のものだけが立つ)。§5.3 の「`server_start` を何度呼んでもよい」はプラグインの側の約束として残す。

- **入口はサーバーとクライアントを 1 つの表にした。** 計画の `start` / `stop` / `connect` / `request` / `close` を、rust-plugin-abi.md と同じく `broker_factory_cabi` が返す 1 つの表にまとめた。今の `broker_factory` / `broker_proxy_factory` の 2 つに分かれていたものも 1 つになる。
- **フレームは「読み口」と「書き口」で受け渡す。** 計画の `request(handle, frame) -> frame` のようにバイト列を丸ごと渡すと、受け取りで「通り道 → プラグインのバッファ → ホストの最終的な領域」と 1 回増える。そこで、受け取りはホストが最終的な領域を `read` に渡して直接書かせ(#339 と同じ考え)、送り出しはプラグインが確保した領域(共有メモリ)へホストが `write` で直接書くことにした。どちらも今の qmp・Zenoh の写しの回数と同じ。
- **プラグインはフレームの形を知らない。** ストリームの区切りはプラグインが自分の長さで付ける(§5.1)。JZF1 の読み書きはホストだけが持つので、フレームの形を変えてもプラグインを作り直さなくてよい。グルーも `juiz_sdk::frame` に依存しない。
- **待ち受けの失敗はエラーで返す。** 今の qmp・Zenoh の `on_start` は log に出して終わるだけで、`start_brokers` が待ち時間切れになって原因が見えなかった。`server_start` は失敗の理由を返す(§5.3)。
- **名前の付け直しと起動済みにするのはホスト。** 今は各ブローカーの `on_start` が `update_broker_name` と `set_started` をしていた。`server_start` が実際の住所を返し、ホストがする(§5.3)。
- **ログの口を最初から入れた。** Process の C ABI(rust-plugin-abi.md §13)では範囲外にしたが、ブローカーは自分のスレッドのエラーがログにしか出ないので入れた(§3.4)。
- **探す順は「conf → 組み込み → 置き場所」。** 計画では「組み込み → conf → 置き場所」と書いたが、今の juiz は conf のプラグインを組み込みより優先している(builtin_broker_factories.rs)ので、それを保った(§6.4)。置き場所は、ほかに無いときにだけ見る。
- **アーカイブ名に ABI の版を入れた。** 版を省いた `install` が、アーカイブを落とさずにリリースの一覧だけで「この juiz で読める最新」を選べるようにするため(§10.2・§10.4)。
- **エラーコードは -12xx。** `juiz_sdk.h` が -9xx を Transformations に、-10xx を C++ の例外に、-11xx を Zig に使っているため(§7.1)。

## 16. Topic の口(ROS 2 ブローカー Step 0、#665)

§13 で範囲外にしていた「サーバーから相手へ一方的に送る形」のうち、Topic を外のミドルウェアの topic として出す・取り込む口を足す。最初の使い手は ROS 2 ブローカー([ros2-broker.md](ros2-broker.md))。入口の表の後ろに項目を足すので、ABI の版は 1 のまま(§9.1)。実装は Step 2(#667)。

この口は、juiz 同士の通り道(§5)とは別のもの。juiz 同士の Topic の push は今までどおり要求・応答で運ぶ(§2 の 7)。この口は、juiz の外(ROS 2 など)にいる相手と Topic をやり取りするためだけに使う。

### 16.1 入口の表に足す項目

```c
typedef struct juiz_broker_entry {
    /* …§3.2 の項目(client_close まで)… */

    /* Topic の口(§16)。info の "topic": 1 のときだけ使う */
    /* 取り込む Topic の一覧の JSON を out に書く(§16.2) */
    int64_t (*topic_imports)(void* server, const juiz_bytes_sink* out,
                             const juiz_bytes_sink* error);
    /* Topic を出し始める。出さないなら *publisher を NULL にして 0 を返す */
    int64_t (*topic_publish)(void* server, juiz_bytes topic_json, void** publisher,
                             const juiz_bytes_sink* error);
    /* 値を 1 つ書く */
    int64_t (*topic_write)(void* publisher, const juiz_topic_sample* sample,
                           const juiz_bytes_sink* error);
    void (*topic_unpublish)(void* publisher);
    /* 取り込みを始める。取り込まないなら *subscriber を NULL にして 0 を返す */
    int64_t (*topic_subscribe)(void* server, juiz_bytes topic_json,
                               const juiz_topic_sink* sink, void** subscriber,
                               const juiz_bytes_sink* error);
    void (*topic_unsubscribe)(void* subscriber);
} juiz_broker_entry;

/* Topic の値 1 つ */
typedef struct juiz_topic_sample {
    uint32_t struct_size;   /* sizeof(juiz_topic_sample) */
    uint32_t encoding;      /* 1: MessagePack の値(§16.3)。2: 本体(画像の生バイト、§16.11) */
    juiz_bytes value;       /* encoding 1 は MessagePack、2 は本体のバイト列 */
    juiz_bytes body_desc;   /* encoding 2 の本体の説明の JSON(§16.11)。1 では空。Step 7(#672)で足した */
} juiz_topic_sample;

/* 取り込んだ値の渡し先。ホストが用意する */
typedef struct juiz_topic_sink {
    uint32_t abi_version;   /* 1 */
    uint32_t struct_size;
    void* ctx;
    /* 値を 1 つ juiz の Topic に push する。push が終わるまで戻らない */
    int64_t (*deliver)(void* ctx, const juiz_topic_sample* sample);
} juiz_topic_sink;
```

- `server` は `server_start` が返したハンドル。Topic の口はサーバーのもの(conf の `brokers` の項目)で、ブローカープロキシ(`broker_proxies`)には無い。
- `info` の JSON に `"topic": 1`(Topic の口の版)を足す(§3.3)。ホストは、`info` に `"topic": 1` があり、かつ `struct_size` が `topic_unsubscribe` までを含むときだけ、この口を使う。`"topic": 1` があるのに `struct_size` が足りないか、6 つの関数ポインタのどれかが null なら `BrokerPluginLoadError`。`"topic"` が無ければ、表に項目があっても使わない(null でもよい)。
- `"topic"` の値がホストの知らない版なら、この口を使わずに warn のログを出す(ブローカーの読み込みはエラーにしない。juiz 同士の通り道は使える)。
- グルー(§8)は、`BrokerPlugin` が Topic の口を実装したときだけ `"topic": 1` を書く(§16.8)。

### 16.2 JSON

`topic_publish`・`topic_subscribe` の `topic_json`:

```json
{
  "name": "robot1/cmd_vel",
  "namespace": "robot1",
  "short_name": "cmd_vel",
  "schema": { "name": "juiz_std.geometry.Twist", "fingerprint": "sha256:…", "avro": { … } }
}
```

| キー | 意味 |
|---|---|
| `name` | Topic の完全な名前(ネームスペース付き、#149) |
| `namespace` / `short_name` | `name` を `split_namespace` で分けたもの |
| `schema` | Topic の型参照(datatype.md §6 の形)。型が無ければ `null`。`topic_publish` では、その Topic に最初に publish を始めた、この System の型付きの Process の戻り値の型。`topic_subscribe` では、`topic_imports` でブローカーが返した型 |

`topic_imports` の `out`:

```json
[ { "name": "scan", "schema": { "name": "juiz_std.sensor.LaserScan", "fingerprint": "sha256:…", "avro": { … } } } ]
```

- `name` は juiz の Topic の完全な名前。`schema` は型参照か `null`(型の無い Topic として取り込む)。
- 取り込む Topic が無ければ `[]`。
- ホストは `server_start` の manifest に `system_uuid`(その System の UUID の文字列)を足す。ブローカーは外へ書くときの印などに使ってよい(ros2-broker.md §9.2)。

### 16.3 値

- `encoding: 1` の `value` は、juiz の値(datatype.md §4 の辞書の表し方)を MessagePack にしたもの。辞書は MessagePack の map(キーは文字列)、配列は array、整数・浮動小数・文字列・真偽・null はそれぞれの型。`bytes` の型も base64 の文字列のまま(MessagePack の bin は使わない。ホストは bin・ext を読めずに断る)。ホストは `rmp-serde` で `serde_json::Value` と行き来する(§16.9)。
- ホストは `Capsule::Value` の値を encoding 1 で渡す。`Capsule::Image` は、プラグインが本体を受け取るときだけ encoding 2 で渡す(§16.11、Step 7 #672)。受け取らないプラグインと `Capsule::Native` には渡さず、Topic ごとに 1 回 debug のログを出す。
- ブローカーは、型参照があれば値をその型で読んでよい(datatype.md §4 のレコードの読み方)。

### 16.4 ホストのすること

出す:

1. ホストは、Topic の口のあるサーバーが起動した後、その System に publish する Process を持つ Topic それぞれについて `topic_publish` を 1 回呼ぶ。後からその System の Process が publish を始めた Topic(`CoreWorker::process_publish_topic`)にも、その時に 1 回呼ぶ。返ったハンドルを Topic に覚える(null なら、そのブローカーにはもう呼ばない)。ただし、型の無い `schema: null` で呼んだ Topic に、後から型付きの Process が publish を始めたときは、ハンドルがあれば `topic_unpublish` してから、その型で `topic_publish` をもう 1 回呼ぶ(型が付いて出せるようになることがあるため)。
2. その Topic の Process(Topic の関数)が値を受けるたびに、次の 2 つのどちらでもなければ、`topic_write` で渡す。
   - ほかの System から転送されてきた値(`PUSHED_FROM` がある、#478)。値を作った System のブローカーが書くので、2 度書かない(ros2-broker.md §9.2 の 1)。
   - そのブローカーの `deliver` から来た値(自分が取り込んだ値を書き戻さない、ros2-broker.md §9.1)。
3. `topic_write` は Topic の関数のスレッド(EC など)から呼ぶ。負の値が返っても Topic の push はエラーにしない。Topic ごとに最初の 1 回は warn、以後は debug のログを出す(#301 の転送先と同じく、送れない宛先があっても送り手を止めない)。

取り込む:

1. ホストは `server_start` の後に `topic_imports` を 1 回呼ぶ。
2. 一覧の各 Topic を作り(まだ無ければ)、ブローカーを、その型の publish 側として Topic に登録する(datatype.md §19.2 の型検査。互換でない subscribe 側があればその Topic は取り込まず、error のログを出す)。
3. `topic_subscribe` で `juiz_topic_sink` を渡す。`deliver` の中で、ホストは値を MessagePack から読み、その Topic に push する(その System の subscribe 側とサブシステムへ届く)。読めなければ負の値(`JUIZ_BROKER_HOST_REFUSED` の扱い、§7.1)を返し、debug のログを出す。

止める:

- `stop`(と `Drop`)では、ホストは覚えているハンドルすべてに `topic_unpublish`・`topic_unsubscribe` を呼んでから `server_stop` を呼ぶ。

### 16.5 プラグインの守ること

- `topic_write` は、相手が受け取ったことを待たずに戻らなければならない(EC の周期を止めないため)。同じ `publisher` に並行に呼ばれてよい。
- `deliver` は、1 つの `subscriber` について 1 つのスレッドから順に呼ぶ(値の順番を保つため)。`deliver` は Topic の push(subscribe 側の Process の実行)が終わるまで戻らないので、ブロックしてよいスレッドから呼ばなければならない(§5.3 の `handle` と同じ)。
- `juiz_topic_sink` と、その `ctx` は `topic_unsubscribe` が戻るまで有効(§4 の例外に足す)。`topic_unsubscribe` は、処理中の `deliver` が戻るのを待ってから戻らなければならない。戻った後は `deliver` を呼んではならない。
- `topic_unpublish` の後、そのハンドルは使わない。ホストは `topic_unpublish` の後に同じハンドルで `topic_write` を呼ばない。
- `topic_imports` の一覧は起動のときに 1 回読む。後から一覧に Topic を足したら、プラグインは `juiz_broker_server_host` の `topic_imports_changed` でホストに知らせる(§16.10、Step 6)。
- panic は §7.2 と同じく境界を越えない。グルーは 6 つの関数を `catch_unwind` で囲み、ホストは `deliver` を囲む。

### 16.6 型の登録所

- ブローカーが取り込んだ Topic の型は、型の登録所(datatype.md §19.4)に載せる(Step 2)。`type/list` の `used_by` には `topic:<Topic の名前>` を入れる。ブローカーを止めたら外す。

### 16.7 試験

- `brokers/tcp_test_broker` に Topic の口を足す(Step 2)。conf の `topic_loopback: { from: <名前>, to: <名前>, schema: … }` で、`from` の Topic に書かれた値を `to` の Topic の取り込みとして返す(同じ System の中で、出す・取り込むの両方と、§16.4 の書き戻しの止め方を試せる)。
- グルーの単体テストは `juiz_core::cabi_host` の上で、System を立てずに(§8 のループバックと同じ考え。0.11 までは juiz_sdk の `broker_cabi::host`、#753)。

### 16.8 グルー

```rust
impl ServerHandle for MyServer {
    fn stop(self);
    // 以下は既定の実装があり、書かなければ Topic の口は無い("topic" を info に書かない)
    const TOPICS: bool = true;
    fn topic_imports(&self) -> Result<Vec<TopicDecl>, BrokerError>;           // TopicDecl { name, schema: Option<TypeSchema 相当の JSON> }
    fn topic_publish(&self, topic: TopicInfo) -> Result<Option<Box<dyn TopicPublisher>>, BrokerError>;
    fn topic_subscribe(&self, topic: TopicInfo, sink: TopicSink) -> Result<Option<Box<dyn TopicSubscriber>>, BrokerError>;
}

trait TopicPublisher: Send + Sync { fn write(&self, value: &[u8]) -> Result<(), BrokerError>; }   // Drop で unpublish
trait TopicSubscriber: Send { }                                                                     // Drop で unsubscribe
// TopicSink: Clone + Send + Sync。sink.deliver(&[u8]) -> Result<(), BrokerError>
```

- 名前と形は Step 2 で決めてよい。グルーは juiz_core にも juiz_sdk の型(`TypeSchema` など)にも依存しなくてよい(schema は JSON のまま渡す)。

Step 2(#667)で決めた形:

```rust
pub trait ServerHandle: Send + Sync + 'static {
    fn stop(self);
    const TOPICS: bool = false;
    fn topic_imports(&self) -> Result<Vec<TopicDecl>, BrokerError> { Ok(vec![]) }
    fn topic_publish(&self, topic: TopicInfo) -> Result<Option<Box<dyn TopicPublisher>>, BrokerError> { Ok(None) }
    fn topic_subscribe(&self, topic: TopicInfo, sink: TopicSink) -> Result<Option<Box<dyn TopicSubscriber>>, BrokerError> { Ok(None) }
}
pub struct TopicDecl { pub name: String, pub schema: Option<serde_json::Value> }
pub struct TopicInfo { pub name: String, pub namespace: String, pub short_name: String, pub schema: Option<serde_json::Value> }
pub trait TopicPublisher: Send + Sync { fn write(&self, value: &[u8]) -> Result<(), BrokerError>; }   // Drop で unpublish
pub trait TopicSubscriber: Send {}                                                                    // Drop で unsubscribe
// TopicSink: Clone + Copy + Send + Sync。sink.deliver(&[u8]) -> Result<(), BrokerError>
```

- `export_broker_plugin!`・`define_broker_entry!` は、6 つの関数を常に表に入れる(`JuizBrokerEntry::with_topic_port`)。`TOPICS` が false なら info に `"topic"` を書かず、関数はエラーを返す。
- `topic_write` のグルーは `encoding` が 1 でなければ断る。`TopicPublisher::write` には値のバイト列だけを渡す。

### 16.9 実装で決めたこと(Step 2、#667)

- **古い表も読む。** ホストは表の大きさを Topic の口の前(`client_close` まで、`juiz_sdk::broker_cabi::BROKER_ENTRY_BASE_SIZE`)と比べ、それより小さいときだけエラーにする。項目は 1 つずつ読み、Topic の口の項目は `struct_size` が足りるときだけ読む。Topic の口を足す前の juiz_sdk で作ったプラグイン(置き場所の Zenoh など)は今までどおり読める。
- **ホスト側の受け渡し**は `juiz_core::cabi_host`(0.11 までは `juiz_sdk::broker_cabi::host`、#753) の `RunningServer::topic_imports`・`topic_publish`・`topic_subscribe` と、ハンドル `TopicPublisherHandle`(`write`・`close`)・`TopicSubscriberHandle`(`close`)。落とすと unpublish・unsubscribe する。`RunningServer` は作ったハンドルを覚えていて、落とされたとき(`server_stop` の前)に閉じていないものを閉じる。閉じた後の `write` は何もせずにエラーを返す。
- **juiz_core** は、Topic の口のあるサーバーが起動したら `CabiTopicPort` を作り、`topic_imports` からの取り込みと、起動より前からある Topic への `topic_publish` を済ませてから System(`CoreStore::topic_ports`)に登録し、その後で起動済みにする。後から publish を始めた Process は `CoreWorker::process_publish_topic` が口に知らせる。起動より前からある Topic に出すときの型は、その Topic の型付きの publish 側のうち Process の ID の順で最初のもの。
- **書き戻しの止め方**: 口の鍵はブローカーの ID(`<type_name>://<name>`)。`deliver` から来た値は、Topic の関数のスレッドに鍵を置いて(`TopicPtr::push_from_external`)push し、Topic の関数は同じ鍵の口へは書かない。`PUSHED_FROM` がある値はどの口へも書かない。
- **取り込んだ Topic の型は、subscribe 側の型検査でも publish 側として比べる**(後から subscribe を始めた Process が互換でなければつながらない)。取り込むときに、すでにつながっている subscribe 側と互換でなければ、その Topic は取り込まない(`topic_subscribe` を呼ばない)。
- **`deliver` の戻り値**: 値が MessagePack として読めない・`encoding` が 1 でないときだけ `JUIZ_BROKER_HOST_REFUSED`。読めた値の push が失敗した(subscribe 側の Process の失敗など)ときは debug のログを出して 0 を返す(ブローカーの責任ではないため)。
- 型の登録所は呼ばれるたびに作り直すもの(datatype.md §19.4)なので、止まった口(`is_closed`)の分を載せないことで「止めたら外す」(§16.6)にした。
- 値の MessagePack は `rmp-serde`(juiz_core の依存に足した)。qmp は #234 で MessagePack をやめているので、§16.3 の「qmp・メッセンジャー系と同じ形」という書き方は直した。
- `conf_dir` を manifest に足すことにした(§5.5)。ros2-broker.md §6 では「相対パスを絶対パスにするのはホストがする」としていたが、ホストは種類ごとのキーのどれがパスかを知らないので、ディレクトリを渡してプラグインが解決する形にした。
- 試験: `tcptest` の `topic_loopback` は 1 組だけ(`from` と `to` が同じでもよい)。取り込みの値は専用のスレッドから順に `deliver` する。juiz_sdk の単体テストは `broker_cabi::topic_tests`(メモリの中のブローカー `memtopic`)、System を通した確認は `brokers/tcp_test_broker/tests/broker/topic.rs`。ほかの System から転送されてきた値を書かないこと(`PUSHED_FROM`)は、既存の転送の仕組み(#478)の印をそのまま使うので、ここでは試していない。

### 16.10 取り込む Topic を後から足す(ROS 2 ブローカー Step 6、#671)

ros2-broker.md §7.7 の型記述サービスのように、起動の後で取り込めるようになる Topic のための口。`juiz_broker_server_host` の後ろに `topic_imports_changed` を足す(§4)。表の後ろに項目を足すので、ABI の版は 1 のまま(§9.1)。

- プラグインは、`topic_imports` の一覧に Topic を足したら `topic_imports_changed(ctx)` を呼ぶ。どのスレッドから呼んでもよく、ホストはすぐに戻る(読み直しはホストの別のスレッドでする)。`server_start` の中(戻る前)に呼んでもよい。
- ホストは知らせを受けたら、別のスレッドで `topic_imports` を読み直し、それまでの一覧で見ていない名前の Topic だけを §16.4 の取り込むの 2・3 と同じに取り込む(Topic を作り、型の登録所に載せ、`topic_subscribe`)。前に見た名前は、型が変わっていても取り込み直さない(取り込めなかった名前も試し直さない)。一覧から消えた名前の取り込みはやめない。
- 起動の取り込み(§16.4 の取り込むの 1)より前に来た知らせは覚えておき、起動の取り込みの後に読み直す(取りこぼさないため)。`stop` の後の知らせは何もしない。
- 古いホストとの組み合わせ: ホストの表の `struct_size` が `topic_imports_changed` を含まない(§16.10 より前の juiz)ときは、プラグインは呼ばない。プラグインは表の大きさを `handle` まで(`juiz_sdk::broker_cabi::BROKER_SERVER_HOST_BASE_SIZE`)と比べ、それより小さいときだけエラーにする(§16.9 の「古い表も読む」と同じ)。
- グルー: プラグインは `ServerHost::topic_imports_changed()` を呼ぶ(ホストが口を持たなければ何もせずに false)。ホストの道具(`juiz_core::cabi_host`(0.11 までは `juiz_sdk::broker_cabi::host`、#753))は `ServerHandler::topic_imports_changed` で知らせを受ける(既定は何もしない)。juiz_core は `ImportsWatch` で知らせを受け、`CabiTopicPort::reimport` で読み直す。
- 試験: `tcptest` の `topic_loopback` に `delay_ms` を足した。起動の時点では `to` を一覧に入れず、その時間の後に足して知らせる(`brokers/tcp_test_broker/tests/broker/topic.rs` の `topics_added_later_are_imported`)。グルーの単体テストは `broker_cabi::topic_tests` の `imports_changed_reaches_the_host`・`old_host_table_has_no_imports_changed`。

### 16.11 画像を本体で渡す(ROS 2 ブローカー Step 7、#672)

画像の Topic を外のミドルウェア(ROS 2 の `sensor_msgs/msg/Image`、ros2-broker.md §7.10)とやり取りするための値の形。画像を MessagePack(base64 の文字列)にせず、画素の生バイトをそのままポインタで渡す。`juiz_topic_sample` の後ろに `body_desc` を足したので、ABI の版は 1 のまま(§9.1)。

- **encoding 2(本体)。** `value` は本体のバイト列、`body_desc` はその説明の JSON。説明は large-data.md §3.4 の本体の説明と同じ形(`{"kind": "image", "width": 1280, "height": 720, "format": "rgb8", "stride": 3840}`)。`shm` は使わない(共有メモリの本体は断る)。画素の形式・`stride`・長さの決まり(リトルエンディアン、本体の長さは `stride × height`、余白のある `stride` は受け手が取り除く)も large-data.md §3.4 のまま。`kind: "array"` の本体も読めるが(ホストは数の配列の Value にする)、ホストが書くのは画像だけ。
- **受け取れることの知らせ。** プラグインは `info` に `"topic_encodings": [1, 2]` を書く(書かなければ `[1]`、§3.3)。ホストは `server_start` の manifest に `"topic_encodings": [1, 2]` を足す(§16.2 の `system_uuid` と同じ)。どちらも 2 が無い相手には encoding 2 を渡さない。プラグインは、ホストが 2 を受け取らないなら、ROS の画像を画像としてでなく、今までどおりレコードとして取り込む(ros2-broker.md §7.10)。
- **出す。** ホストは Topic の関数が受けた `Capsule::Image` を、ロックしたまま `as_bytes()` の領域をそのまま `value` に入れて `topic_write` を 1 回呼ぶ(複製しない)。プラグインは `topic_write` の間にその領域を読み終えるか、自分の領域へ写す(§16.5 の「待たずに戻る」はそのまま)。
- **取り込む。** プラグインは `deliver` に encoding 2 の値を渡す。ホストは説明どおりに `DynamicImage` を作り(1 回写す)、`Capsule::Image` で Topic に push する。説明が読めない・長さが合わないときは `JUIZ_BROKER_HOST_REFUSED`(§16.9 の `deliver` の戻り値と同じ扱い)。
- **古い表との組み合わせ。** 読む側は `struct_size` が `body_desc` の前(`value` まで、`juiz_sdk::broker_cabi::TOPIC_SAMPLE_BASE_SIZE`)以上なら読み、`body_desc` は `struct_size` が含むときだけ読む。#672 より前のグルーは `struct_size` が `sizeof` 以上なら読むので、新しい表(大きい)も読める。古いグルーは encoding 2 を断るが、上の知らせで渡さない。
- **型。** 画像の Topic の型参照は、datatype.md §3.3 の `image`(`TypeSchema::from_data_type(&DataType::Image)`、名前 `image`)。`topic_publish` には、その Topic に publish する `image` の戻り値の Process の型が渡る。取り込むときは `topic_imports` の `schema` にそれを書けば、`image` の引数の Process とつながる(datatype.md §7 の互換)。
- **グルー**(§16.8): プラグインは `ServerHandle::TOPIC_BODIES = true` にし、`TopicPublisher::write_body(&BodyDesc, &[u8])` を実装する(既定は断る)。取り込みは `TopicSink::deliver_body(&BodyDesc, &[u8])`。ホストが受け取るかは `juiz_sdk::broker_cabi::host_accepts_topic_bodies(&manifest)`。ホストの道具は `RunningServer::topic_accepts_bodies`・`TopicPublisherHandle::write_body`、`deliver` の関数は `(encoding, value, body_desc)` を受ける。`BodyDesc` は juiz_sdk の `frame::BodyDesc`(フレームの本体の説明と同じ型)。
- **試験**: `tcptest` の `topic_loopback` は本体もそのまま返す(`brokers/tcp_test_broker/tests/broker/topic.rs` の `images_go_as_bodies`)。グルーの単体テストは `broker_cabi::topic_tests` の `publish_write_and_deliver`(本体の往復)・`old_topic_samples_are_read`(古い表)・`host_bodies_in_manifest`。

## 17. Process の口(ROS 2 ブローカー Step 8、#673)

外のミドルウェアの「要求を送って応答を待つ」仕組み(ROS 2 の service など)と juiz の Process をつなぐ口。§16 の Topic の口と同じ形で、入口の表の後ろに項目を足すので、ABI の版は 1 のまま(§9.1)。最初の使い手は ROS 2 ブローカー(ros2-broker.md §17)。

向きは 2 つある。

| 向き | 中身 |
|---|---|
| 取り込む(外 → juiz) | ブローカーが一覧(`service_imports`)で知らせた外のサービスを、ホストがその System の Process として作る。Process を呼ぶと、ホストが `service_call` でブローカーに引数を渡し、ブローカーが外のサービスを呼んで戻り値を返す |
| 出す(juiz → 外) | ホストがその System の Process を `service_export` でブローカーに渡し、ブローカーが外のサービスの server になる。外から要求が来たら、ブローカーがホストの `call` を呼び、ホストが Process を呼ぶ |

この口も juiz 同士の通り道(§5)とは別のもの。juiz 同士の Process の呼び出しは今までどおり CRUD の要求・応答で運ぶ。

### 17.1 入口の表に足す項目

```c
typedef struct juiz_broker_entry {
    /* …§3.2 の項目、§16.1 の Topic の口(topic_unsubscribe まで)… */

    /* Process の口(§17)。info の "service": 1 のときだけ使う */
    /* 取り込むサービスの一覧の JSON を out に書く(§17.2) */
    int64_t (*service_imports)(void* server, const juiz_bytes_sink* out,
                               const juiz_bytes_sink* error);
    /* 取り込むサービスを使い始める。使わないなら *client を NULL にして 0 を返す */
    int64_t (*service_open)(void* server, juiz_bytes service_json, void** client,
                            const juiz_bytes_sink* error);
    /* 呼ぶ。応答が来るか待ち時間が切れるまで戻らない(§17.3) */
    int64_t (*service_call)(void* client, juiz_bytes args, const juiz_bytes_sink* out,
                            const juiz_bytes_sink* error);
    void (*service_close)(void* client);
    /* Process を外のサービスとして出し始める。出さないなら *service を NULL にして 0 を返す */
    int64_t (*service_export)(void* server, juiz_bytes process_json,
                              const juiz_service_handler* handler, void** service,
                              const juiz_bytes_sink* error);
    void (*service_unexport)(void* service);
} juiz_broker_entry;

/* 出した Process の呼び出し口。ホストが用意する */
typedef struct juiz_service_handler {
    uint32_t abi_version;   /* 1 */
    uint32_t struct_size;
    void* ctx;
    /* Process を呼ぶ。args・戻り値は §17.3。Process が戻るまで戻らない */
    int64_t (*call)(void* ctx, juiz_bytes args, const juiz_bytes_sink* out,
                    const juiz_bytes_sink* error);
} juiz_service_handler;
```

- `server` は `server_start` が返したハンドル。Process の口もサーバーのもの(conf の `brokers` の項目)で、ブローカープロキシには無い。
- `info` の JSON に `"service": 1`(Process の口の版)を足す(§3.3)。ホストは、`info` に `"service": 1` があり、かつ `struct_size` が `service_unexport` までを含むときだけ、この口を使う。`"service": 1` があるのに `struct_size` が足りないか、6 つの関数ポインタのどれかが null なら `BrokerPluginLoadError`。`"service"` が無ければ、表に項目があっても使わない(null でもよい)。知らない版なら、この口を使わずに warn のログを出す(§16.1 の `"topic"` と同じ)。
- Topic の口と Process の口は別に持てる(片方だけでもよい)。ただし表の並びは決まっているので、Process の口だけを持つプラグインも Topic の口の 6 つの項目を置く(null でよい)。
- 読む側は、表が Process の口の前(`topic_unsubscribe` まで、`juiz_sdk::broker_cabi::BROKER_ENTRY_TOPIC_SIZE`)までしかなくても読む(§16.9 の「古い表も読む」と同じ)。

### 17.2 JSON

`service_imports` の `out`(取り込むサービスの一覧)と、`service_open` の `service_json`(その要素 1 つ):

```json
[
  {
    "name": "ros/add_two_ints",
    "type_name": "ros2.example_interfaces.srv.AddTwoInts",
    "description": "ROS 2 service /add_two_ints (example_interfaces/srv/AddTwoInts)",
    "arguments": [
      { "name": "a", "schema": { "name": "long", … }, "default": 0, "description": "" },
      { "name": "b", "schema": { "name": "long", … }, "default": 0, "description": "" }
    ],
    "output_schema": { "name": "ros2.example_interfaces.srv.AddTwoInts_Response", "fingerprint": "sha256:…", "avro": { … } }
  }
]
```

| キー | 意味 |
|---|---|
| `name` | 作る Process の完全な名前(ネームスペース付き、#149)。Process の ID は `core://core/process/<name>::<type_name>` |
| `type_name` | 作る Process の型の名前。juiz の Process の型の名前の規則に従う |
| `description` | Process の説明(管理画面と `profile_full` に出す)。省略時は空 |
| `arguments` | 引数の並び。`schema` は型参照(datatype.md §6 の形)、`default` は既定値(省略時は `null`)、`description` は省略時は空 |
| `output_schema` | 戻り値の型参照。型の無い戻り値なら `null` |

- 取り込むサービスが無ければ `[]`。
- 一覧は `server_start` の後に 1 回読む(§16.10 の後から足す口は、Process の口には足さない。§17.7)。

`service_export` の `process_json`(出す Process 1 つ):

```json
{
  "name": "math/add",
  "namespace": "math",
  "short_name": "add",
  "type_name": "add",
  "identifier": "core://core/process/math/add::add",
  "kind": "process",
  "arguments": [ { "name": "a", "schema": { … }, "default": 0, "description": "" } ],
  "output_schema": { … }
}
```

| キー | 意味 |
|---|---|
| `name` / `namespace` / `short_name` | Process の完全な名前と、それを `split_namespace` で分けたもの |
| `type_name` | Process の型の名前 |
| `identifier` | Process の ID |
| `kind` | `process`(普通の Process と Composite)か `container_process`(Container の Process) |
| `arguments` / `output_schema` | 取り込むの一覧と同じ形。型の無い引数は、Bool・Int・Float・String・Image なら対応する型(`boolean`・`long`・`double`・`string`・`image`)をホストが入れ、Array・Object なら `null`(`ArgumentManifest::effective_schema`)。型の無い戻り値は `output_schema` が `null` |

### 17.3 値

- `service_call` と `call` の `args` は、引数の名前から値への辞書を MessagePack にしたもの(§16.3 の値と同じ表し方)。辞書に無い引数は既定値を使う(ホストの Process の呼び出しと同じ)。
- 戻り値は、`out` に 1 回書く MessagePack の値(§16.3)。書かなければ `null`。
- 画像(`Capsule::Image`)と `Capsule::Native` は、引数にも戻り値にも渡さない(この口で運ぶのは値だけ)。ホストは画像の戻り値を返す Process の呼び出しを、`call` のエラーにする(`the process returned an image, which can not be passed as a service reply`)。
- エラーは負のコードと文(`error` に書く)。`service_call` で外のサービスが見つからないときは `JUIZ_BROKER_UNAVAILABLE`、応答が待ち時間のうちに来ないときは `JUIZ_BROKER_TIMEOUT`、ほかは `JUIZ_BROKER_ERROR`。`call` で Process が失敗したときは `JUIZ_BROKER_HOST_REFUSED` と、その文。引数が読めないときも `JUIZ_BROKER_HOST_REFUSED`。

### 17.4 ホストのすること

取り込む:

1. ホストは、Process の口のあるサーバーが起動した後に `service_imports` を 1 回呼ぶ。
2. 一覧の各項目について、`service_open` を呼び、ハンドルが返ったら、その名前と型の Process を System に作る(Process の型の factory は登録しない。conf の `processes` からは作れない)。同じ ID の Process がもうあるときは作らず、error のログを出す。作った Process は、ほかの Process と同じく呼べ、接続でき、`process/list`・管理画面に出る。引数と戻り値の型は型の登録所(datatype.md §19.4)に載る。
3. その Process を呼ぶと(`call`・`execute`、EC・接続からも)、ホストは引数を MessagePack の辞書にして `service_call` を呼び、戻り値を読んで Process の戻り値にする。`service_call` が負の値を返したら、Process の呼び出しのエラーにする(文は `<broker>: service '<name>' failed. <プラグインの文>`)。
4. `service_call` は呼び出し元のスレッド(Process を呼んだスレッド)から呼ぶ。同じ `client` に並行に呼んでよい。

出す:

1. ホストは、Process の口のあるサーバーが起動した後、その System の Process(`processes`・`container_processes` にあるもの。Process のプロキシと、このブローカーが取り込んだ Process は除く)それぞれについて `service_export` を 1 回呼ぶ。後から作られた Process(`CoreWorker::create_process`・`create_container_process`)にも、その時に 1 回呼ぶ。返ったハンドルを覚える(null なら、その Process はもう渡さない)。
2. Process が消されたら(`destroy_process`・`destroy_container_process`)、そのハンドルに `service_unexport` を呼ぶ。
3. `call` が呼ばれたら、ホストは引数を読み、Process を呼び(引数を渡して実行する。`call` の HTTP API と同じ)、戻り値を MessagePack にして `out` に書く。

止める:

- `stop`(と `Drop`)では、ホストは覚えているハンドルすべてに `service_close`・`service_unexport` を呼んでから `server_stop` を呼ぶ(§16.4 の Topic の口のハンドルと一緒に)。取り込んだ Process は System に残るが、呼ぶとエラーになる(`<broker>: the broker is stopped`)。

### 17.5 プラグインの守ること

- `service_call` は、外の相手の応答を待ってよい(ブロックしてよい)。待ち時間はプラグインが決める(conf に書かせる)。同じ `client` に並行に呼ばれてよい。
- `call` は Process の実行が終わるまで戻らないので、ブロックしてよいスレッドから呼ばなければならない(§5.3 の `handle` と同じ)。並行に呼んでよい(ホストは呼び出しごとに Process を呼ぶ。Process の中の排他は Process の側の決まり)。
- `juiz_service_handler` と、その `ctx` は `service_unexport` が戻るまで有効(§4 の例外に足す)。`service_unexport` は、処理中の `call` が戻るのを待ってから戻らなければならない。戻った後は `call` を呼んではならない。
- `service_close` は処理中の `service_call` が戻るのを待ってから戻ってよい(ホストは閉じる前に新しい呼び出しを止める)。`service_close`・`service_unexport` の後、そのハンドルは使わない。
- panic は §7.2 と同じく境界を越えない。グルーは 6 つの関数を `catch_unwind` で囲み、ホストは `call` を囲む。

### 17.6 グルー

```rust
pub trait ServerHandle: Send + Sync + 'static {
    // …§16.8 の Topic の口…
    const SERVICES: bool = false;   // true にすると info に "service": 1 を書く
    fn service_imports(&self) -> Result<Vec<ServiceDecl>, BrokerError> { Ok(vec![]) }
    fn service_open(&self, service: ServiceDecl) -> Result<Option<Box<dyn ServiceClient>>, BrokerError> { Ok(None) }
    fn service_export(&self, process: ProcessInfo, handler: ServiceHandler) -> Result<Option<Box<dyn ServiceExport>>, BrokerError> { Ok(None) }
}
pub struct ServiceDecl { pub name: String, pub type_name: String, pub description: String,
                         pub arguments: Vec<ServiceArgument>, pub output_schema: Option<serde_json::Value> }
pub struct ServiceArgument { pub name: String, pub schema: Option<serde_json::Value>, pub default: serde_json::Value, pub description: String }
pub struct ProcessInfo { pub name: String, pub namespace: String, pub short_name: String, pub type_name: String,
                         pub identifier: String, pub kind: String,
                         pub arguments: Vec<ServiceArgument>, pub output_schema: Option<serde_json::Value> }
pub trait ServiceClient: Send + Sync { fn call(&self, args: &[u8]) -> Result<Vec<u8>, BrokerError>; }   // Drop で service_close
pub trait ServiceExport: Send {}                                                                      // Drop で service_unexport
// ServiceHandler: Clone + Copy + Send + Sync。handler.call(&[u8]) -> Result<Vec<u8>, BrokerError>
```

- `export_broker_plugin!`・`define_broker_entry!` は、6 つの関数を常に表に入れる(`JuizBrokerEntry::with_service_port`)。`SERVICES` が false なら info に `"service"` を書かず、関数はエラーを返す。
- ホスト側の道具は `juiz_core::cabi_host`(0.11 までは `juiz_sdk::broker_cabi::host`、#753) の `RunningServer::has_service_port`・`service_imports`・`service_open`・`service_export` と、ハンドル `ServiceClientHandle`(`call`・`close`)・`ServiceExportHandle`(`close`)。落とすと閉じる。`RunningServer` は作ったハンドルを覚えていて、落とされたとき(`server_stop` の前)に閉じていないものを閉じる。

### 17.7 決めたこと(Step 8、#673)

- **取り込みを後から足す口は作らない。** 取り込むサービスは conf に型(`.srv`)を書いて並べる(ros2-broker.md §17.2)ので、起動の時点で一覧が決まる。Topic の口の §16.10 は ROS 2 の型記述サービスで型を後から取るためのもので、サービスの型を後から取ることは ros2-broker.md §14 に残した。
- **取り込んだ Process に factory を登録しない。** factory を置くと conf の `processes` で同じ型の Process を作れてしまうが、その Process は外のどのサービスにもつながらない。Process はブローカーが一覧に書いた分だけ作る。
- **ハンドルを持つ形にした**(`service_open` → `client`)。名前で呼ぶ形(`service_call(server, name, …)`)にすると、ホストは呼ぶたびにサーバーのハンドルを取らなければならず、止める処理と呼び出しの間の決まりが Topic の口と揃わないため。
- **出すかどうかはブローカーが決める**(ホストは System の Process を全部渡す)。§16.4 の Topic と同じく、外の仕組みの知識をホストに持たせないため。
- **試験**: `brokers/tcp_test_broker` に `service_loopback: { from: <出す Process の名前>, to: <取り込む Process の名前>, type_name, arguments, output_schema }` を足した。`to` の Process を呼ぶと、`from` の Process に出した口(`call`)をそのまま呼ぶ(同じ System の中で、出す・取り込むの両方を試せる。`brokers/tcp_test_broker/tests/broker/service.rs`)。グルーの単体テストは `broker_cabi::service_tests`(メモリの中のブローカー `memservice`)。
