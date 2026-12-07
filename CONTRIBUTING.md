# juiz の開発に参加する

juiz 本体をソースからビルドし、テストを実行するための情報です。
juiz を使ってロボットやIoT機器のソフトウェアを開発する方法は、[公式サイト](https://openjuiz.github.io/ja/)を見てください。

## 必要環境

- Rust 1.89 以降(依存クレート uuid 1.28 の要件。`rust-version` もこれに合わせています)
- Python 3.10 以降と開発用ヘッダー（Python 連携に PyO3 を使うため。Ubuntu なら `python3-dev`）。CI では 3.10 と 3.14 で確かめています
- C++ の機能要素をビルドする場合は CMake と C++17 対応のコンパイラ

## ビルドとインストール

```terminal
git clone https://github.com/OpenJUIZ/juiz.git
cd juiz
cargo build
```

ビルドすると `target/debug/juiz` コマンドとサンプルの機能要素が生成されます。
`juiz` コマンドをインストールする場合は以下を実行します。

```terminal
cargo install --path juiz_app
```

### Swagger UI を使う

HTTP ブローカーは Swagger UI（`/docs`）を提供します（juiz_core と juiz_app の feature `swagger-ui`、既定でオン）。
OpenAPI 定義は `/api-docs/openapi.json` で取得できます。
Swagger UI が要らない場合は `--no-default-features` を付け、必要な feature（`embed-python` など）だけを指定してビルドします。

```terminal
cargo install --path juiz_app --no-default-features --features embed-python
```

### QUIC (qmp) ブローカー

QUIC (qmp) ブローカーも Zenoh と同じく C ABI のブローカーとして別のリポジトリ [OpenJUIZ/juiz_qmp_broker](https://github.com/OpenJUIZ/juiz_qmp_broker) に移しました(issue #661・#662)。juiz には組み込まず、使うときは `juiz broker install qmp` で入れます([docs/spec/broker-plugin-abi.md](docs/spec/broker-plugin-abi.md) §10・§15)。入れていなければ、名前の解決で別の機械につなぐ既定の経路は http になります。テストとベンチもそちらのリポジトリにあります。juiz_qmp_broker も juiz_sdk・juiz_core・`brokers/broker_suite` を git の依存(`rev` 固定)で使うので、ブローカー共通のスイートや C ABI のグルーを変えたときは `rev` を上げて CI を確かめてください。

### Zenoh ブローカー

Zenoh ブローカーは C ABI のブローカーとして別のリポジトリ [OpenJUIZ/juiz_zenoh_broker](https://github.com/OpenJUIZ/juiz_zenoh_broker) に移しました(issue #639・#640)。juiz には組み込まず、使うときは `juiz broker install zenoh` で入れます([docs/spec/broker-plugin-abi.md](docs/spec/broker-plugin-abi.md) §10)。テストとベンチもそちらのリポジトリにあります。juiz_zenoh_broker は juiz_sdk・juiz_core・`brokers/broker_suite` を git の依存(`rev` 固定)で使うので、ブローカー共通のスイートや C ABI のグルーを変えたときは、juiz_zenoh_broker の `rev` を上げて CI を確かめてください。

### LAN の自動発見(mDNS)

ネーミングサービスの LAN の自動発見([docs/spec/naming.md](docs/spec/naming.md) §11)は、juiz_core と juiz_app の feature `naming-mdns`(既定でオフ、依存は `mdns-sd`)です。ふだんの `cargo build` / `cargo test`、`scripts/test.sh` では入りません。feature なしでも、TXT の読み書きなどの単体テスト(`naming::lan::tests`)と、`--advertise`・`--lan` を無視する警告のテスト(cli の `mdns::`)は走ります。

触ったときは手元で `scripts/test-naming-mdns.sh` を実行します。同じ機械の中で広告して見つけるので、マルチキャストが自分に戻ってくる網が要ります(cli テストはポート 8170 を使います)。CI では `test-linux.yml` の `naming-mdns` ジョブが、別のキャッシュで同じスクリプトを実行します。

```terminal
scripts/test-naming-mdns.sh
```

### OpenTelemetry

OpenTelemetry([docs/spec/telemetry.md](docs/spec/telemetry.md))は、juiz_core と juiz_app の feature `otel`(OTLP/gRPC)と `otel-http`(OTLP/HTTP も)です。どちらも既定でオフで、ふだんの `cargo build` / `cargo test`、`scripts/test.sh` では入りません。feature なしでも、conf の読み方の単体テスト(`telemetry::tests`)は走ります。

触ったときは手元で `scripts/test-otel.sh` を実行します。in-memory の exporter で span を確かめるので、collector は要りません。CI では `test-linux.yml` の `otel` ジョブが、別のキャッシュで同じスクリプトを実行します。

```terminal
scripts/test-otel.sh
```

### Python 連携の feature

Python の Process などを読み込む機能は、juiz_core の feature で切り替えます。

| feature | 内容 |
|---|---|
| `embed-python`(既定) | juiz の中で Python インタプリタを起動する。ネイティブバイナリ(juiz_app)向けで、libpython にリンクする |
| `extension-module` | juiz を Python の拡張モジュールとして Python プロセスの中で動かす(pip で入れる juiz 向け、issue #88)。libpython にはリンクしない。`default-features = false` と一緒に使う |
| `python` | Python プラグインの読み込みだけを有効にする(上の2つが内部で使う) |

Python を使わないなら、次のように既定の feature を外すと libpython なしで起動するバイナリになります。このとき Python のプラグインを読み込もうとするとエラーになります（`--features swagger-ui` は Swagger UI を残すためのものです）。

```terminal
cargo install --path juiz_app --no-default-features --features swagger-ui
```

Python で機能要素を書く場合は pyjuiz パッケージをインストールするか、`bindings/pyjuiz` に PYTHONPATH を通してください。

```terminal
pip install ./bindings/pyjuiz
```

### pip で入れる juiz(bindings/juiz_py)

`bindings/juiz_py` は、Rust のツールチェーンなしで `pip install juiz-cli` だけで `juiz` コマンドを使えるようにする PyPI パッケージ `juiz-cli` です(`juiz` は既存の `julz` と紛らわしいとして PyPI に登録できない)(issue #88)。juiz_app の feature `python-entry` と juiz_core の `extension-module` を使った abi3 の拡張モジュールを [maturin](https://www.maturin.rs/) でビルドします。Python から `import juiz` で使うデコレータは pyjuiz にあるので、拡張モジュールは `juiz_cli` という名前にしています。ルートのワークスペースには入れていません(ワークスペースをまとめてビルドすると `embed-python` と `extension-module` が同時に有効になるため)。

```terminal
pip install maturin ./bindings/pyjuiz
cd bindings/juiz_py
maturin build --release --features naming-mdns   # 公開する wheel と同じく LAN の自動発見を入れる(入れないとスモークテストが落ちる)
pip install target/wheels/juiz_cli-*.whl
python tests/smoke_test.py                          # juiz_examples_python のディレクトリを渡すとサンプルも動かす
```

CI では `.github/workflows/juiz-wheels.yml` が Linux(x86_64・aarch64、manylinux)、macOS(arm64・x86_64)、Windows(x86_64)の wheel をビルドし、それぞれでスモークテストと [juiz_examples_python](https://github.com/OpenJUIZ/juiz_examples_python) のサンプルを動かします。wheel には常に feature `naming-mdns`(LAN の自動発見、docs/spec/naming.md §11.6)を入れます。qmp・Zenoh は入れません(使う人は `juiz broker install qmp`・`juiz broker install zenoh`、issue #640・#662)。
v* タグを打つと `.github/workflows/pypi-publish.yml` が pyjuiz を公開したあと、これらの wheel を PyPI の `juiz-cli` として公開します。そのため版上げでは、`bindings/juiz_py/pyproject.toml` の `version` と `pyjuiz==` の版、`bindings/juiz_py/Cargo.toml` の `version` もタグに揃えてください(揃っていないと公開しません)。

C++ のサンプルは CMake でビルドします。

```terminal
cmake -S examples/cpp -B examples/cpp/build
cmake --build examples/cpp/build
```

Haskell のサンプル(`examples/haskell`)は cabal でビルドします。GHC 9.6 以降と cabal が必要です(Linux / macOS / Windows)。
先に `cargo build` で `target/debug` に libjuiz_sdk を作ってから実行すると、できた共有ライブラリが `target/` に置かれます。

```terminal
examples/haskell/build.sh
```

Zig のサンプル(`examples/zig`)は、Zig 向けのライブラリ zigjuiz(`bindings/zigjuiz`、issue #573)を使って `zig build` でビルドします。Zig は 0.17.x だけに対応します(版を 1 つに固定しています、issue #571)。
Haskell と同じく、先に `cargo build` を済ませてから実行すると、できた共有ライブラリが `target/` に置かれます。
zig コマンドの名前は環境変数 `ZIG` で変えられます(pip の `ziglang` パッケージなら `ZIG="python3 -m ziglang"`)。

```terminal
examples/zig/build.sh
bindings/zigjuiz/tests/compile_errors/check.sh "$PWD/target/debug"   # zigjuiz の comptime の検査 (scripts/test.sh も実行する)
```

### OpenCV のコンポーネントをビルドする

`examples/rust/component/juiz_opencv` は OpenCV を使うため、通常の `cargo build` には含まれません(`default-members` の外)。
opencv クレートがビルド時に libclang で OpenCV のヘッダを読むので、OpenCV の開発パッケージと libclang が必要です。Ubuntu では次のようにします。

```terminal
sudo apt-get install libopencv-dev clang libclang-dev
cargo build -p juiz_opencv
cargo test -p juiz_opencv    # カメラや画面を使わない処理(画像の変換、色変換、ファイルの読み書き)のテスト
```

CI では `.github/workflows/test-linux.yml` の `opencv` ジョブ(Ubuntu)で同じことを実行しています。

### VS Code + Dev Containers で開発する

`.devcontainer/` に、CI と同じ環境(Ubuntu 24.04、Rust stable、CMake、Clang、Python 3 と pyjuiz の依存パッケージ)のコンテナ設定があります。
Docker と VS Code の Dev Containers 拡張機能を入れた状態でリポジトリを開き、コマンドパレットから「Dev Containers: Reopen in Container」を選ぶとコンテナ内で開発できます。
`PYO3_PYTHON` と `PYTHONPATH` は設定済みなので、コンテナ内のターミナルで CI と同じ手順でビルドとテストができます。

```terminal
scripts/test.sh
```

HTTP ブローカーの 8000 番ポートはホストに転送されるので、ホストのブラウザから http://localhost:8000/docs を開けます。

`.vscode/` には、コンテナの内外どちらでも使える VS Code の設定があります。

- `extensions.json`: 推奨拡張機能(rust-analyzer、CodeLLDB など。devcontainer と同じもの)
- `settings.json`: 保存時の clippy チェック、rust-analyzer のビルド先の分離(`target/rust-analyzer`)など
- `tasks.json`: CI と同じ手順のビルド・テスト(「Tasks: Run Build Task」「Tasks: Run Test Task」)
- `launch.json`: CodeLLDB で `juiz` コマンドや juiz_core の単体テスト・統合テストをデバッグ実行する設定

## テスト

テストの置き場所・名前・実行のしかたの決まりです(issue #518 の整理で決めたもの)。

いまのテストはまだこの決まりにそろっていません。置き場所と名前は issue #521〜#525 で順に移します(juiz_core の integration は #521、テストバイナリの集約は #523、pyjuiz は #525 で済み)(下の「移行中の扱い」)。新しく書くテストの関数名は今から決まりに合わせてください。

### テストを実行する

`scripts/test.sh` が、テストの前提になる準備(ワークスペースの `cargo build`、C++ の例の cmake ビルド、Haskell の例の cabal ビルド、Zig の例の zig build、Python の例が使うパッケージの確認と `PYTHONPATH=bindings/pyjuiz` の設定)を済ませてから `cargo test -- --test-threads=1` を実行します。CI(`.github/workflows/test-linux.yml` など)も同じスクリプトを使います。

```terminal
scripts/test.sh                              # すべてのテスト
scripts/test.sh -p juiz_core                 # cargo test に渡す引数
scripts/test.sh -p juiz_core -- p_apply      # -- 以降はテストバイナリに渡す(テスト名の絞り込みなど)
scripts/test.sh -p juiz_core --test integration -- core::system   # juiz_core の統合テストをモジュール名で絞り込む
scripts/test.sh --prepare-only               # 準備だけ行う
```

必要なものは Rust、CMake と C++ コンパイラ、Python 3 と pyjuiz の依存パッケージ(`python3 -m pip install pyyaml httpx pillow numpy`)です。足りないものがあれば、スクリプトがその旨と入れ方を表示して止まります。
GHC と cabal は任意で、無ければ Haskell の例のビルドとテスト(`plugins::haskell::process`)を飛ばします(CI では `JUIZ_REQUIRE_HASKELL=1` にして飛ばしません)。Zig 0.17 も任意で、無ければ Zig の例のビルドとテスト(`plugins::zig`)を飛ばします(CI では `JUIZ_REQUIRE_ZIG=1`)。`juiz pkg create -b haskell` の雛形を作ってパッケージにするテスト(juiz_app の `cli` の `pkg::`)は、Linux では patchelf も使い、無ければ飛ばします。
`cargo test` だけを実行すると、例のプラグインを読み込むテスト(`core::system` や `brokers::*_api` など)は失敗します。そのときのエラーには、見つからなかったプラグインのパスや足りない Python モジュールと、必要な準備が表示されます。

テストは `--test-threads=1` で 1 件ずつ走らせます。CLI のテスト(juiz_app の `cli`)は起動した juiz を固定のポート(8000 番台)で指すため、並列にするとポートがぶつかって落ちます。juiz_core の統合テストはポート 0 で起動するようにした(#750)ので、並列でも通ります(使用中のポートの扱いそのものを確かめる `core::subsystem`・`brokers::port_fallback` は固定のポートのまま、`core::subsystem` はファイルの中で 1 つずつ動かします)。

Rust 以外のテスト:

| 対象 | 置き場所 | 実行 |
|---|---|---|
| pyjuiz | 単体で動くもの: `bindings/pyjuiz/test/unit/*_test.py`。juiz の System が要るもの: `bindings/pyjuiz/test/system/*_test.py` | unit は `cd bindings/pyjuiz && python test/run_unit_tests.py` が集めて 1 本ずつ別プロセスで実行する(`python test/run_unit_tests.py ipc` のように名前の一部で絞り込める)。CI は `python.yml` が同じスクリプトを使うので、足すときにワークフローの変更は要らない。system は Rust の統合テスト(`pyjuiz::` と `datatype::python`)が System を起動してから実行する |
| 管理画面 | `webui/tests/*.test.ts` | `cd webui && npm test`(`node --test`)。CI は `webui.yml` |

### カテゴリと置き場所

テストは「何を確かめるか」で次のカテゴリに分け、カテゴリごとに置き場所を決めます。迷ったら、そのテストが何を起動するか(何も起動しない / System を起動する / juiz コマンドを起動する / 外のビルドを呼ぶ)で選んでください。

| カテゴリ | 中身 | 置き場所 |
|---|---|---|
| unit | 1 つのモジュールの中だけを確かめる。プラグインもネットワークも使わない | 各クレートの `src/` 内の `#[cfg(test)] mod tests` |
| api | 1 つのクレートの公開 API を外から確かめる。プラグインは使わない | `<クレート>/tests/`。クレートごとに 1 本のバイナリにまとめる(下の「1 クレート 1 バイナリ」) |
| integration | System を起動し、プラグインを読む | `juiz_core/tests/integration/<機能>/`。言語ごとの違いは機能の下に置く。言語の読み込みそのもの(ABI・例外・値の受け渡し)は `plugins/<言語>/` |
| broker | どのブローカーでも同じになるべき確認を、各ブローカーで走らせる | ブローカー共通のスイート `brokers/broker_suite`(下の「ブローカー共通のスイート」)+ ブローカーごとの追加分 |
| cli | `juiz` コマンドを子プロセスで動かす | `juiz_app/tests/cli/` |
| slow | テストの中で外のビルド(cargo・cmake・cabal)を呼ぶ。いまは juiz_app の `cli` の `pkg::slow::`(雛形を Rust・C++・Haskell でビルドする 6 件) | 置き場所はカテゴリ本来の場所のまま、そのファイルの中の `mod slow` に入れる(モジュールパスに `slow::` が入る)。`-- --skip slow::` で外せる |
| bench | 計測。ふだんは走らせない | 置いてある tests の下の `bench/`。`#[ignore]` を付け、release で手動実行する(下の「ベンチマークを実行する」) |

integration の分け方は**機能が先、言語は下**です。何が壊れたかを機能で探すことが多いためです。

```text
juiz_core/tests/integration/
  main.rs                 # mod を並べるだけ
  common/                 # 共通の部品(logger、System の起動など)
  transformations/
    mod.rs
    core.rs               # 言語によらない部分
    rust.rs  python.rs  cpp.rs  haskell.rs
    cross_system.rs
  composition/ ...
  plugins/                # 言語の読み込みそのもの
    cpp/  haskell/  python/  rust/  zig/
  bench/
    image_transfer.rs  composite.rs ...
```

1 クレート 1 バイナリ: `tests/` 直下のファイルは 1 本ずつ別のテストバイナリになり、それぞれがクレートと依存を丸ごとリンクします(juiz_app や qmp では 1 本 100MB を超える)。テストは `tests/<まとまり>/main.rs`(juiz_core なら `tests/integration/main.rs`)から `mod` で読み、`tests/` 直下にはファイルを足さないでください。いまのまとまりは次のとおりです。

| クレート | バイナリ(`--test`) | 置き場所 |
|---|---|---|
| juiz_core | `integration` | `juiz_core/tests/integration/` |
| juiz_app | `cli` | `juiz_app/tests/cli/`。feature python-entry のテストだけは埋め込み Python を使うので別の `python_entry_test` |
| juiz_sdk | `api` | `juiz_sdk/tests/api/` |
| juiz_tcp_test_broker | `broker` | `brokers/tcp_test_broker/tests/broker/`(C ABI のブローカーの確認、公開しない) |

ブローカーの組み込みの登録(`register_builtin_cabi_broker` など)や `#[global_allocator]`、`#[no_mangle]` の関数は 1 つのバイナリの中のすべてのテストに効きます。足すときは、同じバイナリのほかのテストに影響しないかを確かめてください。テストで使う conf やプラグインのソース、golden ファイルは `tests/` の下の別ディレクトリ(`confs/`、`python/`、`golden/` など)に置きます。

### ブローカー共通のスイート

どのブローカーでも同じになるべき確認は、公開しないクレート `brokers/broker_suite`(`juiz_broker_suite`)に置き、各ブローカーのテストから呼びます。juiz_core・juiz_tcp_test_broker は版を書かない path の dev-dependency で使います(crates.io に公開するときには外されます)。juiz の外の OpenJUIZ/juiz_zenoh_broker・OpenJUIZ/juiz_qmp_broker(#661・#662)は git の依存で使います。

C ABI のブローカー(docs/spec/broker-plugin-abi.md)は、フレームの処理を juiz_core の共通の処理(`juiz_core::cabi`)に任せるので、試験用の小さな TCP ブローカー `brokers/tcp_test_broker`(種類名 `tcptest`、juiz_core に依存しない)でスイートを走らせて、その共通の処理を確かめます。

| モジュール | 中身 | 走らせるブローカー |
|---|---|---|
| `api` | BrokerProxy の API を一通り呼ぶ確認(`check_all` と個々の `check_*`)。相手の System の中身は `Fixture` で渡す | core・local・HTTP・IPC(`juiz_core/tests/integration/brokers/*_api.rs`)、qmp・Zenoh(juiz_qmp_broker・juiz_zenoh_broker) |
| `data` | 画像・数の配列・Topic の push をフレームで送る確認と、そのための Process | IPC・qmp・Zenoh(juiz_qmp_broker・juiz_zenoh_broker) |
| `remote` | 別の System のブローカーに繋ぐテストの本体(API・組み込み・ネームスペース・Composite・型・Transformations・モデル)。ブローカーの違いは `RemoteBroker`(型名・プラグイン名・ポートのずらし・組み込みの登録)で渡す | tcptest・qmp・Zenoh(juiz_qmp_broker・juiz_zenoh_broker)(各 `tests/broker/*.rs` は `#[test]` から呼ぶだけ) |
| `golden` | ワイヤ形式のゴールデンテスト(下の「安全網」) | HTTP(juiz_core の `brokers::wire_format`)・tcptest(`tests/broker/wire_format.rs`) |
| `fixture` / `support` | Rust の例だけを読んだ System の設定(`RUST_ONLY`)と、小さな部品(`int_of`・`find_process` など) | |

- ブローカーを足すときは、`api::check_all` と(フレームで送るなら)`data` の確認を走らせるテストを書き、そのブローカーだけの確認(HTTP の自分宛ての識別子、qmp の切断、Zenoh の共有メモリ、IPC のソケットの片付けなど)はそのブローカーのテストに置きます。
- ブローカーによって応答の形が違うもの(EC の値が `__value__` で包まれるかどうかなど)は、スイートの側で両方を受け付けます(`support::unwrap_value`)。違いをそろえるのは別の issue で扱います。
- 確認を足すときは、すべてのブローカーで通ることを確かめます(qmp・Zenoh は juiz_qmp_broker・juiz_zenoh_broker の `scripts/test.sh` に `JUIZ_SRC` で手元の juiz を渡す)。

### 名前

- **ファイル名・モジュール名**は機能名だけにします。`_test` は付けません(ディレクトリがテストであることと分類を表します)。例: `transformations/cross_system.rs`。
- ただし `literals`・`names`・`errors` のように、それだけでは何のことか分からない名前は避けます(`idl_literals`、`namespace_names` などにする)。
- **テスト関数名**は「何をすると・どうなる」を英語の文で書きます。`test_` 接頭辞、`_test` 接尾辞は付けません。
  - 良い例: `call_with_omitted_argument_uses_default`、`connect_rejects_mismatched_types`、`remove_subsystem_drops_topic_forwarding`
  - 避ける例: `test_call`、`call_test`、`test1`
- **Python を使うテスト**(埋め込み Python で Python の Process・Container を読むもの、pyjuiz を動かすもの)は、モジュールパスか関数名に `python` か `pyjuiz` を入れます(例: `plugins::python::`、`pyjuiz::`、`core_broker_api_with_rust_python_cpp_plugins`)。CI の Python 3.10 のジョブは、この名前で選んだテストだけを走らせます(下の「CI のジョブ」)。
- 関数名がモジュールパスと合わさって読めれば十分です。`transformations::cross_system::lookup_follows_remote_parent` のように、モジュールで言えていることを関数名で繰り返す必要はありません。
- **補助関数**(`#[test]` の付かない関数)はテスト関数と見分けやすい動詞で始めます(`start_system`、`check_profile`、`make_conf` など)。複数のファイルで使うものは `common/` に置きます。
- Python と TypeScript のテストは、それぞれの道具が集める名前(`*_test.py`、`*.test.ts`)に従います。中の関数名は Rust と同じく「何がどうなる」で書きます。

### 絞り込み

テストはモジュールパスで絞り込みます。ディレクトリを機能で分けているので、機能や言語の単位で走らせられます。

```terminal
scripts/test.sh -p juiz_core --test integration -- transformations::          # Transformations の統合テストすべて
scripts/test.sh -p juiz_core --test integration -- transformations::python    # その Python の分だけ
scripts/test.sh -p juiz_core --test integration -- plugins::haskell::         # Haskell の読み込み
scripts/test.sh -p juiz_core --test integration -- plugins::zig::             # Zig の読み込み
scripts/test.sh -p juiz_app --test cli -- package::                           # juiz コマンドの .juizapp の分だけ
scripts/test.sh -p juiz_app --test cli -- --skip slow::                       # 外のビルドを呼ぶ遅いものを外す
scripts/test.sh -- --skip slow::                                              # 全体から遅いものを外す
scripts/test.sh -p juiz_core -p juiz_app --tests -- python pyjuiz             # Python を使うものだけ(CI の Python 3.10 と同じ)
```

### CI のジョブ

`test-linux.yml` の rust ジョブは、埋め込む Python の下限(3.10)と最新(3.14)の 2 版で走ります。版で結果が変わり得るのは埋め込み Python に関わるテストだけなので、全テスト(slow と Haskell・Zig を含む)を走らせるのは 3.14 だけにし、3.10 では名前に `python` か `pyjuiz` を含むテストと python-entry のテストだけを走らせます(#524)。

Python を使うのに名前に `python` も `pyjuiz` も入っていないテストは、3.10 で確かめられません。足したテストが Python を使うか分からないときは、Python を起動できない状態で走らせて確かめられます(Python を使うテストは `Fatal Python error` で落ちる)。

```terminal
PYTHONHOME=/nonexistent cargo test -p juiz_core --test integration -- --exact <テストのパス> --test-threads=1
```

macOS・Windows(`test-macos.yml`・`test-windows.yml`)は 1 版で、それぞれ決まったテストを走らせます。

### テストを書くときの決まり

- **logger**: 1 本のバイナリで全テストが走るので、`env_logger::try_init()` ではなく `common::logger::init()` を使います。
- **テストの道具**: juiz_core の feature `testing`(`juiz_core::testing`、#750)を dev-dependencies で入れて使います。
  - `TestSystem`: conf の JSON を書かずに System を組む。`.http()` で HTTP ブローカーをポート 0 で立て、`.process_fn(manifest, 関数)` で Rust の関数の Process を登録する。プラグインなど、ほかの conf の項目は `.conf(key, value)`・`.option(key, value)` で書く。
  - `SystemTestExt`(System に生える): `http_port()`・`http_address()`・`http_proxy()` で実際のポートと自分への BrokerProxy、`mastersystem_conf()` で「この System を親にする」conf の値を取る。
  - 待ち: `thread::sleep` で待たずに、`wait_until(what, timeout, 条件)`・`wait_for`(値を返す)・`wait_ok`(最後のエラーを添える)・`try_wait_until`(panic しない)を使います。「しばらく何も起きない」ことは `assert_stays(what, 時間, 条件)` で確かめます。上限の目安は `TIMEOUT`(30 秒)。
- **ポート**: HTTP ブローカーはポート 0(`TestSystem::http()` か conf の `"port": 0`)で立て、実際のポートは `system.http_port()` で取ります。サブシステムにするときは、同じポートを指定して使用中の相手を親にする(adopt_master)のではなく、子の conf の `mastersystem` に `master.mastersystem_conf()` を入れます。HTTP ブローカーを使わない System は `"option": { "http_broker": { "start": false } }` にします(書かないと既定の 8000 番で立ち、ほかのテストの System を親にすることがあります)。使用中のポートの扱いそのものを確かめるときだけ固定のポートを使い、ほかのテストが使っていない番号を選びます(`grep -rn "80[0-9][0-9]" */tests brokers/*/tests` などで確かめる)。
- **組み込みのブローカー**: テストで組み込みにするときは、プロセス全体の `register_builtin_cabi_broker` ではなく、その System だけの `System::with_builtin_cabi_broker`(`TestSystem::builtin_cabi_broker`)を使います。ほかのテストの System に漏れません。
- **前提が無いとき**: 任意の道具(GHC・cabal・patchelf など)が無いときは、テストの中で理由を表示して早めに戻ります(`scripts/test.sh` が CI で必須にしているものは除く)。黙って通さず、何を飛ばしたかを出力に残してください。
- **既定でスキップしない**: 失敗するからといって `#[ignore]` を付けたりテストを消したりしません。`#[ignore]` は bench と、手で条件を用意するテスト(理由を `#[ignore = "..."]` に書く)だけに使います。
- **何を確かめるか**: 1 つのテスト関数では 1 つの振る舞いを確かめます。同じ準備で複数の振る舞いを確かめたいときは、準備を補助関数にして関数を分けます。

### 消す・まとめるとき

重なっているテストを消すときは次に従います。

- 同じ経路を同じ入力で確かめているものは、新しい方を残します。
- ブローカーの違いだけのものはブローカー共通のスイートに寄せ、ブローカー固有の確認(qmp の切断、Zenoh の共有メモリなど)だけ個別に残します。
- 消すテストは、PR の本文に「どのテストに含まれるか」を 1 件ずつ書きます。
- カバレッジ(行)が下がらないことを確かめます(`cargo llvm-cov`、CI では `coverage.yml` を手動で実行できます)。

### 移行中の扱い

置き場所と名前は次の順にそろえます。それぞれが終わるまでは、そのテストは今の場所に足してかまいません(関数名だけは上の決まりに合わせる)。

| issue | 内容 |
|---|---|
| #521 | `juiz_core/tests/integration` を機能ごとのディレクトリに分け、名前を決まりにそろえる。ベンチを `bench/` へ(済み) |
| #522 | ブローカー共通のスイート(juiz_core の `brokers::{core,local,http,ipc}_api`、qmp・Zenoh の `*_broker_api_test` と、ほぼ同じ写しの qmp・Zenoh の tests をまとめる)(済み) |
| #523 | `juiz_app`・qmp・Zenoh・`juiz_sdk` のテストをクレートごとに 1 本のバイナリへ(済み) |
| #524 | slow の印と、Python 3.10 のジョブで走らせるテストの絞り込み(済み) |
| #525 | pyjuiz のテストを `unit/`・`system/` に分け、unit を自動で集める形に(済み) |

### 安全網(ゴールデンテストと公開 API の一覧)

中身を動かしても外から見える形が変わらないことを、次の 2 つで確かめます(issue #743)。どちらも、形を変えるつもりの PR では一覧・golden を作り直して差分を PR に含め、理由を本文に書きます。

**ワイヤ形式のゴールデンテスト**: ブローカー共通のスイートの `golden` モジュールが、BrokerProxy の API を決まった順に一通り呼び、CRUD の層を通る要求と応答をすべて記録して `brokers/broker_suite/golden/wire_format/<ブローカー>.json` と比べます。HTTP は juiz_core の `brokers::wire_format`、C ABI は juiz_tcp_test_broker の `wire_format` で走ります。2 つの golden がエラーの文面を除いて同じであることは juiz_broker_suite の単体テスト(`golden::tests`)が確かめます。UUID・住所・時刻・プラグインのパスなど実行ごとに変わる値はならしてから比べ、一覧の並び順は見ません。

```terminal
scripts/test.sh -p juiz_core --test integration -- wire_format          # HTTP
scripts/test.sh -p juiz_tcp_test_broker --test broker -- wire_format    # C ABI
JUIZ_UPDATE_GOLDEN=1 cargo test -p juiz_core --test integration -- wire_format --test-threads=1   # golden を作り直す
JUIZ_UPDATE_GOLDEN=1 cargo test -p juiz_tcp_test_broker --test broker -- wire_format --test-threads=1
cargo test -p juiz_broker_suite --lib                                    # 2 つの golden を比べる
```

違ったときは、最初に違う記録と場所を出して失敗し、実際の記録全体を `target/golden-actual/<ブローカー>.json` に書きます。途中で止まるときは `JUIZ_GOLDEN_TRACE=1` で記録をその場で出せます。API を足したら `golden::scenario` にも呼び出しを足してください。

**公開 API の一覧**: juiz_core・juiz_sdk・juiz_macro・juiz_types の公開 API を [cargo-public-api](https://github.com/cargo-public-api/cargo-public-api) で `docs/public-api/<クレート>.txt` に書き出してあります。CI(`public-api.yml`)が今のソースと比べ、違えば差分を出して失敗します。nightly と cargo-public-api の版は出力が揺れないよう固定しています(スクリプトの先頭を参照)。

```terminal
rustup toolchain install nightly-2026-12-06 --profile minimal
cargo install cargo-public-api --version 0.53.0 --locked
scripts/public-api.sh            # 一覧を作り直す
scripts/public-api.sh --check    # CI と同じ確認
```

### ベンチマークを実行する

ベンチマークは統合テストの中に `#[ignore]` で置いてあり、ふだんのテストでは走りません。数字が意味を持つよう release で実行し、結果は表(Markdown)で出力されます。

```terminal
# 別プロセスへの画像の受け渡し(720p / 1080p / 4K、HTTP と同じプロセス内の比較、issue #230)
cargo test --release -p juiz_core --test integration -- bench::image_transfer --ignored --nocapture --test-threads=1
# Composite と接続の比較(Python の段は scripts/test.sh と同じ準備が要る、issue #169)
PYTHONPATH=bindings/pyjuiz cargo test --release -p juiz_core --test integration -- bench::composite --ignored --nocapture --test-threads=1
# OpenTelemetry の span で Process の call 1 回がどれだけ増えるか(feature otel の有無で 2 回、issue #711)
cargo test --release -p juiz_core --test integration -- bench::telemetry --ignored --nocapture --test-threads=1
cargo test --release -p juiz_core --features otel --test integration -- bench::telemetry --ignored --nocapture --test-threads=1
```

qmp・Zenoh ブローカーのベンチは OpenJUIZ/juiz_qmp_broker・OpenJUIZ/juiz_zenoh_broker のリポジトリにあります。

`bench::image_transfer` は、テストバイナリ自身を別プロセスの juiz として起動し(HTTP はポート 8050、IPC は名前 image_transfer_bench)、そこへ HTTP・IPC で画像を渡します。プラグインは使わないので、事前の準備は要りません。

## リリース

`v*` タグ(例: `v0.0.26`)を打つと、次のワークフローがそれぞれ公開します。どれもタグの版と各パッケージの版が一致しないと公開せず、公開済みの版は飛ばすので、途中で失敗したらマージ後のコミットにタグを打ち直せば続きから公開されます。

| ワークフロー | 公開先 | 公開するもの | 認証 |
|---|---|---|---|
| `publish.yml` | crates.io | juiz_types / juiz_idl / juiz_pkg / juiz_macro / juiz_sdk / juiz_std_types / juiz_webui / juiz_core / juiz_app | シークレット `CARGO_REGISTRY_TOKEN` |
| `pypi-publish.yml` | PyPI | pyjuiz、juiz-cli | Trusted Publishing(環境 `pypi`) |
| `sdk-release.yml` | GitHub Releases | libjuiz_sdk とヘッダのアーカイブ `juiz_sdk-<版>-<ターゲット名>.tar.gz`(Linux x86_64・aarch64、macOS arm64・x86_64)と `.zip`(Windows x86_64)、Zig の zigjuiz のアーカイブ `zigjuiz-<版>.tar.gz` | `GITHUB_TOKEN` |
| `hackage-publish.yml` | Hackage | hsjuiz(パッケージとドキュメント) | シークレット `HACKAGE_TOKEN` |

版上げでは次のファイルの版をそろえます。

- `Cargo.toml`(`[workspace.dependencies]`)、`Cargo.lock`、`juiz_types` / `juiz_idl` / `juiz_pkg` / `juiz_macro` / `juiz_sdk` / `juiz_std_types` / `juiz_webui` / `juiz_core` / `juiz_app` の `Cargo.toml`
- `bindings/pyjuiz/setup.py`、`bindings/juiz_py/pyproject.toml`(`version` と `pyjuiz==`)、`bindings/juiz_py/Cargo.toml`、`bindings/juiz_py/Cargo.lock`
- `bindings/hsjuiz/hsjuiz.cabal` の `version`(と `bindings/hsjuiz/CHANGELOG.md`)
- `bindings/zigjuiz/build.zig.zon` の `version`(`scripts/package-zigjuiz.sh` は juiz_sdk の版と違うと止まります)

libjuiz_sdk のアーカイブは `scripts/package-juiz-sdk.sh` で作り、利用者は `juiz sdk install`(`juiz_app/src/sdk.rs`、#548)か、juiz を入れずに `scripts/install-juiz-sdk.sh <版>`(Windows は `scripts/install-juiz-sdk.ps1 <版>`)で取得します。アーカイブの名前・置き場所を変えるときは、この 3 つをそろえます。
アーカイブには CMake の `find_package(juiz_sdk)` 用の `lib/cmake/juiz_sdk/juiz_sdkConfig.cmake`(元は `bindings/cppjuiz/cmake/juiz_sdkConfig.cmake`)が入り、
`sdk-release.yml` は `bindings/cppjuiz/tests/find_package` をそのアーカイブでビルドして確かめます。
`scripts/check-hsjuiz-package.sh <展開したアーカイブ>` は、hsjuiz を sdist から(Hackage から入れたときと同じ形で)そのアーカイブだけを使ってビルドできるか確かめます。
zigjuiz のアーカイブ(`bindings/zigjuiz` と C のヘッダの写し)は `scripts/package-zigjuiz.sh` で作り、利用者は `zig fetch --save https://github.com/OpenJUIZ/juiz/releases/download/v<版>/zigjuiz-<版>.tar.gz` で取り込みます(issue #578)。
`juiz pkg create -b zig` の雛形の `scripts/dev.sh` もこの URL を使う(`juiz_pkg` の `zigjuiz_url`)ので、名前・置き場所を変えるときはそろえます。
`scripts/check-zigjuiz-package.sh <zigjuiz のアーカイブ> <展開した libjuiz_sdk のアーカイブ>` は、そのアーカイブを手元の HTTP サーバーから `zig fetch --save` で取り込み、プラグインをビルドして開けるか確かめます(`sdk-release.yml` が Linux x86_64 と macOS arm64 で実行します)。
対応する Zig の版は 1 つだけで、`juiz の版 ↔ Zig の版` の表は `bindings/zigjuiz/README.md` の「対応する Zig の版」にあります。Zig の新しい版への移行は 1 件ずつ issue にし、`test-linux.yml`・`sdk-release.yml` の `ZIG_VERSION`、zigjuiz の build.zig・build.zig.zon、雛形(`juiz_pkg/templates/zig`)をそろえて上げます。
juiz は C++ / Haskell のプラグインを開いたとき、プラグインが読み込んだ libjuiz_sdk の `juiz_sdk_build_info` を自分の juiz_sdk と比べ、版が違えばエラー、Rust コンパイラの版だけが違えば警告にします。

Hackage への公開には、Hackage のアカウント(アップロード権限つき)で作った API トークンを、リポジトリのシークレット `HACKAGE_TOKEN` に登録しておきます。
登録していないあいだは、`hackage-publish.yml` は確認(sdist・ドキュメントの作成とビルド)だけ行い、警告を出して公開を飛ばします(ほかのワークフローの公開には影響しません)。

### 保守用の枝(release/0.1)

0.1 系は保守用の枝 `release/0.1` で直し、機能追加は `main`(次の 0.2 系)で進めます。保守する枝はいつも 1 本だけにし、0.2.0 を出したら `release/0.1` の保守は止めます。

- `release/0.1` には不具合の修正だけを入れます。機能追加や API の変更は入れません。
- 修正はまず `main` への PR で入れ、マージ後にそのコミットを `release/0.1` へ cherry-pick します(`git cherry-pick -x <コミット>` で元のコミットを記録し、`release/0.1` を向いた PR にします)。`main` ですでに形が変わっていて同じ直し方ができないときは、`release/0.1` 向けに別に直します。
- `release/0.1` を `main` にまとめてマージすることはしません(修正は `main` に先に入っているため)。
- パッチ版(0.1.1、0.1.2 …)を出すときは、`release/0.1` の上で上の「版上げでそろえるファイル」を版上げする PR を作ってマージし、そのマージ後のコミットに `v0.1.x` のタグを打ちます。リリース作成画面から打つときは Target に `release/0.1` を選びます。
- 公開のワークフローはタグを打ったコミットにあるものが動くので、`release/0.1` の上のワークフローも公開できる状態に保ちます(ワークフローの修正も cherry-pick します)。
- crates.io・PyPI・Hackage には古い系列の版も後から出せます。GitHub Releases は、v*.*.* のタグの中で一番新しい版のときだけ「Latest」になります(`sdk-release.yml`)。
- テスト(`test-linux.yml`・`test-macos.yml`・`test-windows.yml`・`python.yml`・`webui.yml`)は `main` と同じく `release/**` への push でも動きます。

## リポジトリ構成

| ディレクトリ | 内容 |
|---|---|
| `juiz_sdk` | 機能要素を開発するための crate |
| `juiz_macro` | `#[juiz_process]` などのマクロ |
| `juiz_types` | Process の引数・戻り値のデータ型 (Avro のスキーマ、指紋、互換性。juiz_sdk に依存しない) |
| `juiz_idl` | IDL (.jidl) の生成器 `juiz-idl` (.avsc・JSON Schema・Rust のコード、build.rs ヘルパ。`juiz idl` からも呼べる)。`juiz_idl/test_package` は生成したコードのテスト。組み込みの標準の型 `juiz_std` の JIDL は `juiz_idl/std` |
| `juiz_pkg` | 雛形を作る `juiz-pkg`(`juiz pkg create` / `juiz pkg add` / `juiz pkg target` からも呼べる、[docs/spec/pkg.md](docs/spec/pkg.md))。テンプレートは `juiz_pkg/templates/`(build.rs でバイナリに埋め込む)。設計文書 `juizdesign.yaml` の JSON Schema は `juiz_pkg/schema/`([docs/spec/design.md](docs/spec/design.md)) |
| `juiz_std_types` | 標準の型 `juiz_std` の Rust のクレート (組み込みの JIDL から作る)。`juiz_std_types/test_package` は `extern_path` のテスト |
| `juiz_core` | 機能要素を実体化・管理するコア (CoreBroker, Broker など) |
| `juiz_app` | `juiz` コマンド |
| `brokers` | 追加のブローカー実装 (C ABI の試験用の `juiz_tcp_test_broker`、共通のテスト `juiz_broker_suite`。qmp・Zenoh は OpenJUIZ/juiz_qmp_broker・OpenJUIZ/juiz_zenoh_broker) |
| `ecs` | 実行コンテキスト (TimerEC, OneShotEC, MainLoopEC) |
| `bindings` | C (`cjuiz`: libjuiz_sdk の C の関数の宣言 `juiz_sdk.h`)、C++ (`cppjuiz`)、Haskell (`hsjuiz`)、Zig (`zigjuiz`)、Python (`pyjuiz`、pip で入れる `juiz` コマンドの `juiz_py`)、JavaScript 向けバインディング |
| `examples` | Rust / C++ / Python / Haskell / Zig のサンプル |
| `webui` | ブラウザで系を確認する管理画面 (TypeScript + React)。[webui/README.md](webui/README.md) |
| `docs/spec` | 実装の基準にする仕様書 (下の「仕様書」) |

## 層と名前の決まり

juiz 本体のリファクタリング(issue #742)で、コードを動かすときの目安にする決まりです。いまのコードはまだこの決まりにそろっていません。そろえるのはリファクタリングの各 Step で、新しく書くコードは今から合わせてください。

### 層

```text
プラグインの作者 ─ juiz_sdk(Process・Container を書くための型とマクロ、C ABI のグルー)
                      ▲            ▲ juiz_macro・juiz_types
                      │
juiz_app(juiz コマンド) ─▶ juiz_core
                                │
   ┌────────────────────────────┼──────────────────────────────┐
   │ System(起動・conf の読み込み・サブシステム)                    │
   │   └ CoreBroker(BrokerProxy の各トレイトの実装。外からの要求の入口)  │
   │       └ CoreWorker(登録所を束ねる。名前解決・Proxy・プラグイン)    │
   │           └ 登録所(core/registries: Process・ContainerProcess・      │
   │               Container・EC・Topic。Composite・接続の扱いも)         │
   │ ブローカー(外とのやり取り)                                         │
   │   CRUDBroker ─ crud_callback_container(文字列の要求 → CoreBroker) │
   │   HTTP・IPC・local・C ABI(cabi)のサーバーとクライアント            │
   │   CRUDBrokerProxyAdapter(型付きの呼び出し → 文字列の要求)            │
   │ プラグインの読み込み(plugin: Rust の C ABI・C++・Python・Haskell・Zig)│
   └───────────────────────────────────────────────────────────────┘
```

- 目標は「下の層は上の層を呼ばない」ことです。登録所(`juiz_core/src/core/registries/`)は CoreWorker や CoreBroker を知らず、System を起動しなくても作って単体で試せます(各ファイルの `tests`)。Process・Container などを足す・消す処理のうち、1 つの登録所で済むもの(Factory を探す、名前と ID の検査、作って登録する)は登録所に書きます。登録所をまたぐもの(Container を消すときに ContainerProcess・Transformations・3D モデルを片付けるなど)は CoreWorker が登録所を束ねて行います(リファクタリング Step 6、#749)。
- CoreBroker(`juiz_core/src/brokers/core_broker/`)は API の種類ごとにファイルを分け、トレイトの実装は CoreWorker と登録所へ渡すだけにします。サブシステム・マスターシステムの追加と取り外しは `subsystems.rs`、再帰の一覧でつながった System をたどる計画は `walk.rs` にあります。
- CoreWorker はまだブローカーの名前解決(`core_worker/proxies.rs`)とプラグインの読み込み(`core_worker/plugins.rs`)を持っています。Container の Factory がプラグインの Container を作るときに CoreWorker を受け取るためです。
- 外とのやり取りの形(ワイヤ形式)は CRUD の層(`CRUDBrokerProxy` の create・read・update・delete と、その応答)で決まります。この形はゴールデンテストで固定しています(下の「テスト」の「安全網」)。
- CRUD の API の対応表(クラス名・関数名・create/read/update/delete の種類・パラメータ・引数・戻り値の型)は `juiz_core/src/brokers/crud/api.rs` の 1 か所に書きます。クライアント(`CRUDBrokerProxyAdapter`)は表の定数で要求を送り、サーバー(`crud_callback_container`)は表の定数に受け口を登録します。API を足すときは、表に 1 行足してから両側で使い、`golden::scenario` にも呼び出しを足します。表とサーバーの受け口が 1 対 1 であることは単体テストが、クライアントが表にないパラメータを付けていないことはデバッグビルドの検査が確かめます。
- HTTP の OpenAPI 定義(`/api-docs/openapi.json`)のパス・パラメータ・説明も同じ表から作ります(`juiz_core/src/brokers/http/http_router/openapi.rs`、[#747](https://github.com/OpenJUIZ/juiz/issues/747))。行の `///` が操作の説明、`returns` が 200 の説明、`body` が本体の説明、`"名前" = "説明"` がパラメータの説明になります。実装のための覚え書きは `//` で書きます。HTTP にしか無いもの(`container/model` の生のバイト列・304 など)だけ utoipa の `#[utoipa::path]` で書き、表から作ったものを置き換えます。API を変えたら `npm run gen:api -- http://localhost:8000` で `webui/src/api/openapi.json` と `openapi.gen.ts` を作り直します。
- juiz_app(juiz コマンド)は、System を立てて動くサブコマンドを `juiz_app/src/commands/`、いくつものサブコマンドで使う表示を `juiz_app/src/display/` に置きます(リファクタリング Step 9、#752)。サブコマンドは「結果を返す関数」(System や BrokerProxy から値を取って返す。表示しない)と「表示する関数」(結果を文字列にする。System を使わない)に分け、`on_*` は両方を呼んで標準出力に書くだけにします。System は `commands::with_system`・`with_server_system`・`with_server_proxy` で立てます(関数が失敗しても System を止めてから、そのエラーを返します)。エラーは表示せずに `Err` で返し、`main_with_args` が標準エラーに `error: <原因までつないだ文>` と書いて終了コード 1 にします。System を立てないサブコマンド(`name`・`broker`・`sdk`・`import`・`model check`・`pack` など)は `juiz_app/src/` 直下にあり、同じく標準エラーと終了コード 1 です。
- juiz_sdk にはプラグインの作者が使うもの(マクロ、値、manifest・profile、識別子、型、`ContainerImpl`、C ABI のグルー)だけを置きます。ホストの実行時の部品(`Process` トレイトと `ProcessPtr`、接続のトレイト、`ContainerPtr`、`JuizObject`、ブローカーの C ABI のホスト側 `juiz_core::cabi_host`)は juiz_core にあります(リファクタリング Step 10、#753。仕分けは [docs/refactoring/sdk-split-0.12.md](docs/refactoring/sdk-split-0.12.md))。Container に登録された ContainerProcess の一覧は `ContainerPtr` が持ちます。
- System の conf は `SystemConfig`、EC・Transform・Pose 通知・Anchor の manifest / profile は型(`ExecutionContextManifest`・`ExecutionContextProfile`・`TransformProfile` など)で受け渡します(リファクタリング Step 11、#754。一覧は [docs/refactoring/config-profile-types-0.12.md](docs/refactoring/config-profile-types-0.12.md))。BrokerProxy のトレイトに API を足すときも、戻り値は `Value` でなく型にし、ワイヤの JSON はゴールデンテストで確かめます。

### 名前の規則

Rust の API の名前は次に合わせます。既存の名前はリファクタリング Step 8(#751)で改名し、旧名は `#[deprecated]` で 1 minor(0.11 の間)残し、0.12.0 で消しました。改名の一覧は [docs/refactoring/rust-api-renames-0.11.md](docs/refactoring/rust-api-renames-0.11.md) です。

- **取得**は `<もの>(&self, id)`(例: `process(&id)`)。見つからないことがふつうにあるなら `Option` を返します。`from_id`・`from_identifier`・`_ref` は付けません。
- **作る・消す**は `create_<もの>` / `destroy_<もの>`。できあがったものを登録所に入れる・出すだけなら `register_<もの>` / `deregister_<もの>`。
- **共有のための包み**: `Arc<RwLock<…>>`・`Arc<Mutex<…>>` を包む型の名前は `…Ptr` にそろえます。`Holder`・`Wrapper` は使わず、何を足す包みなのか(役割)で名付けます。`Core` は「トレイトの共通部分を持つ構造体」(`ObjectCore` など)の意味にだけ使います。
- **builder** の形は `with_<もの>(self, …) -> Self`、状態を変えるものは `set_<もの>(&mut self, …)`。値を返すだけのものに `get_` は付けません。
- **改名するとき**は、新しい名前に本体を移し、古い名前は `#[deprecated(since = "<次の minor>", note = "use <新しい名前>")]` を付けて新しい名前を呼ぶだけにします。`#[deprecated]` は `pub use` には効かないので、型は `pub type` の別名、関数は包みで残します。トレイトは別名を置けないので、外で実装されているものは改名しません。
- 同じ意味には同じ語を使います(`identifier` と `id`、`execution_context` と `ec` を 1 つの API の中で混ぜない)。綴りの誤り(`calbacks`・`singal` など)は見つけたら直します。
- 外から見える名前(conf のキー、CLI のサブコマンド、HTTP のパス、pyjuiz の関数名)は、conf・pyjuiz・webui・サイト・サンプルに響くので、今回のリファクタリングでは変えません。候補は [docs/refactoring/external-names.md](docs/refactoring/external-names.md) に集めています。

## 仕様書

複数の Step に分けて実装する機能は、最初に仕様を `docs/spec/` に書き、各 Step の実装はそれに従います。実装で仕様を変えるときは、同じ PR で仕様書も直します。

- [Composition(Composite Process / CompositeContainerProcess)](docs/spec/composition.md)(issue #164)
- [データ型(IDL・データモデル・指紋・互換性)](docs/spec/datatype.md)(issue #163)
- [遅延評価(Capsule::Native)](docs/spec/lazy-evaluation.md)(issue #3)
- [アプリ配布形式(.juizapp)](docs/spec/app-package.md)(issue #282)
- [Rust プラグインの C ABI](docs/spec/rust-plugin-abi.md)(issue #291)
- [ブローカーのプラグインの C ABI](docs/spec/broker-plugin-abi.md)(issue #634)
- [雛形生成コマンド(juiz pkg)](docs/spec/pkg.md)(issue #455)
- [設計文書(juizdesign.yaml)](docs/spec/design.md)(issue #592)
- [Transformations(Container の位置姿勢と座標変換)](docs/spec/transformations.md)(issue #366)
- [Container の 3D モデル(ContainerModel)](docs/spec/container-model.md)(issue #379)
- [Zenoh ブローカー](docs/spec/zenoh-broker.md)(issue #487。実装は OpenJUIZ/juiz_zenoh_broker)
- [ROS 2 ブローカー](docs/spec/ros2-broker.md)(issue #664。実装は OpenJUIZ/juiz_ros2_broker)
- [Manifest と Profile の用語](docs/spec/manifest-profile.md)(issue #503)
- [ネーミングサービス(名前からブローカーの接続先を引く)](docs/spec/naming.md)(issue #289)
- [条件付きデータフロー(apply 接続・値なし・`run_on: updated`)](docs/spec/conditional-dataflow.md)(issue #643)
- [OpenTelemetry(トレース・メトリクス・ログ)](docs/spec/telemetry.md)(issue #709)

## ライセンス

明示的に別の意思表示をしない限り、このリポジトリに提出されたコントリビューションは、Apache-2.0 ライセンスの定義に従い、追加の条件なしに MIT OR Apache-2.0 のデュアルライセンスで提供されるものとします。詳しくは [README のライセンス](README.md#ライセンス) を見てください。
