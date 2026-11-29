# juiz_idl

[juiz](https://github.com/OpenJUIZ/juiz) の IDL (`.jidl`) の生成器です。`.jidl` と手で書いた `.avsc` を読み、次のものを書き出します。

- `<完全名>.avsc`: 型ごとの Avro のスキーマ (juiz の型の正本)
- `<完全名>.schema.json`: 辞書での値の表し方の JSON Schema 2020-12
- `<namespace>.processes.json`: `process` / `container` 宣言のシグネチャ
- Rust: struct / enum と `juiz_sdk::types::JuizType` の実装
- Rust の雛形 (`-g rust-skeleton`): `process` / `container` 宣言から、本体が `todo!()` のコンポーネント `<namespace>.skeleton.rs`
- Python・C++・Haskell・Zig の雛形 (`-g python-skeleton`・`cpp-skeleton`・`haskell-skeleton`・`zig-skeleton`): 同じく `<namespace>.skeleton.py`・`<namespace>.skeleton.cpp`・`<CamelCase の名前空間>Component.hs`・`<名前空間の . を _ にしたもの>_component.zig` (pyjuiz・cppjuiz・hsjuiz・zigjuiz のコンポーネント。型は `-g python`・`cpp`・`haskell`・`zig` のものを使う)
- C++ (`-g cpp`): 名前空間ごとのヘッダ (`robot.geometry.h`) と全部を読み込む `juiz_idl.h` に struct / enum class と cppjuiz の `juiz::type_traits` の特殊化 (ヘッダのみ)
- Haskell (`-g haskell`): 名前空間ごとのモジュール (`Robot/Geometry.hs`) に record・直和型と hsjuiz の `JuizType` / `FromCapsule` / `ToCapsule` のインスタンス (Template Haskell なし)
- Zig (`-g zig`): 名前空間ごとのファイル (`robot/geometry.zig`) と全部を読み込む `juiz_idl.zig` に、素の struct / enum と型の情報 `juiz_type` (辞書との変換は zigjuiz が行う)
- TypeScript (`-g typescript`): 名前空間ごとの `robot.geometry.ts` と `juiz_idl.ts` に interface・文字列リテラルの union と型参照 (管理画面・`bindings/js` 用、実行時の依存なし)
- Python (`-g python`): 名前空間ごとのパッケージ (`robot/geometry/__init__.py`) に dataclass / enum.Enum と、`process` / `container` 宣言の型付きクライアント (pyjuiz を使う)

仕様は [docs/spec/datatype.md](https://github.com/OpenJUIZ/juiz/blob/main/docs/spec/datatype.md) の §9・§16・§18・§20〜§24 にあります。

## コマンド

```sh
cargo install juiz_idl
juiz-idl -o out -g avsc,json-schema,processes,rust idl/geometry.jidl
```

`juiz` コマンド (juiz_app) からは `juiz idl …` で同じことができます。

## build.rs から使う

```toml
[dependencies]
juiz_sdk = "0.0"

[build-dependencies]
juiz_idl = "0.0"
```

```rust
// build.rs
fn main() {
    juiz_idl::build::compile(&["idl/geometry.jidl"]).unwrap();
}
```

```rust
// src/lib.rs。名前空間 robot.geometry の型は robot::geometry::Pose2D になる
include!(concat!(env!("OUT_DIR"), "/juiz_idl.rs"));
```

## Process の雛形を作る

```sh
juiz-idl -o src -g rust-skeleton idl/geometry.jidl   # src/robot.geometry.skeleton.rs ができる
```

ほかの言語は `-g python-skeleton`・`-g cpp-skeleton`・`-g haskell-skeleton`・`-g zig-skeleton` です。雛形から 1 つのパッケージ (ビルドと `.juizapp` の設定まで) を作るなら `juiz pkg create <name> -b <lang> --idl <file.jidl>` を使います。

できたファイルを `src/lib.rs` などにコピーして `todo!()` の本体を書きます。型は `crate::robot::geometry::Pose2D` のように参照するので、クレートの一番上で `juiz_idl.rs` を読み込んでおきます。雛形は一度作って手で直していくものなので、build.rs では作りません。

## Python から使う

```sh
juiz-idl -o gen -g python idl/geometry.jidl   # gen/robot/__init__.py, gen/robot/geometry/__init__.py ができる
```

`gen` を `sys.path` (juiz の conf の `option.pythonpath` など) に入れて使います。

```python
from juiz import juiz_process
from robot.geometry import Pose2D, MoveToClient

@juiz_process
def move_to(target: Pose2D, speed: float = 1.0) -> Pose2D:   # 引数は Pose2D のまま届く
    ...

pose = MoveToClient.connect('move_to0', port=8000)(Pose2D(...))  # 型付きクライアント
```

## C++ から使う

CMake の関数 `juiz_generate_types()` (juiz の `bindings/cppjuiz/cmake/juiz_idl.cmake`) が、ビルドのときにヘッダを作ります。

```cmake
include(${JUIZ_HOME}/bindings/cppjuiz/cmake/juiz_idl.cmake)
juiz_generate_types(my_component IDL idl/geometry.jidl DEPENDS idl/common.jidl)
```

```cpp
#include "juiz/juiz.h"
#include "juiz_idl.h"
using robot::geometry::Pose2D;

static auto move_to_manif = ProcessManifest("move_to")
    .add_typed_arg<Pose2D>("target", "")
    .add_float_arg("speed", "", 1.0)
    .returns<Pose2D>();
std::optional<Pose2D> move_to(const Pose2D& target, double speed) { ... }
COMPONENT_PROCESS_FACTORY(move_to_manif, move_to);
```

戻り値の record は辞書にせず C++ の値のまま渡り、同じコンパイラでビルドした C++ の Process はそのまま (複製せずに) 受け取ります。

## Haskell から使う

```sh
juiz-idl -g haskell -o gen idl/geometry.jidl   # gen/Robot/Geometry.hs など
```

cabal の `hs-source-dirs` に `gen` を足し、`other-modules` に `Robot.Geometry` などを書きます。

```haskell
import Juiz
import Robot.Geometry

moveToManifest :: ProcessManifest
moveToManifest = processManifest "move_to"
  & addTypedArgNoDefault (Proxy :: Proxy Pose2D) "target" ""
  & addFloatArg "speed" "" 1.0

moveTo :: Pose2D -> Double -> IO Pose2D   -- output_schema は結果の型から載る
```

フィールドの関数は型名 + フィールド名 (`pose2DPosition`、`point2DX` など)、列挙の構築子は型名 + 記号 (`MotorModeIdle`) です。

## Zig から使う

```sh
juiz-idl -g zig -o gen idl/geometry.jidl   # gen/robot/geometry.zig と gen/juiz_idl.zig
```

ふつうは zigjuiz の build.zig の `juiz.addTypes(.{ .files = &.{b.path("idl/geometry.jidl")} })` がビルドのときに作り、
`juiz_idl.zig` を根にしたモジュールを返します。`addPlugin` の `.imports` に `juiz_types` という名前で渡します (bindings/zigjuiz/README.md)。

```zig
const types = @import("juiz_types");
const Pose2D = types.robot.geometry.Pose2D;

fn moveTo(args: struct { target: Pose2D, speed: f64 = 1.0 }) !Pose2D { // output_schema は戻り値の型から載る
    return args.target;
}
```

フィールド名は IDL のまま (`position.x`)、列挙の記号は snake_case の小文字 (`.idle`) です。

## TypeScript から使う

```sh
juiz-idl -g typescript -o gen idl/geometry.jidl   # gen/robot.geometry.ts と gen/juiz_idl.ts
```

```typescript
import { type Pose2D, Pose2DType } from "./gen/robot.geometry.js";

const target: Pose2D = { position: { x: 1, y: 0 }, theta: 0, frame: "map", comment: null };
await fetch(`/api/process/call?identifier=${id}`, {
  method: "PATCH",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify({ target }),
});
console.log(Pose2DType.fingerprint); // .avsc と同じ指紋
```

値は juiz が JSON で受け渡す辞書の形そのままです (`bytes` は base64 の文字列、`T?` は `T | null`)。

## 標準の型 juiz_std

`juiz_std/common.jidl` (`Time`・`Header` など)、`juiz_std/geometry.jidl` (`Point2D`・`Pose2D`・`Pose`・`Twist` など)、`juiz_std/sensor.jidl` (`ImageInfo`・`Imu`・`LaserScan`・`Range`)、`juiz_std/model.jidl` (`ContainerModelInfo`) は juiz-idl に組み込まれていて、ファイルがなくても import や入力に書けます。

```text
namespace my.robot;
import idl "juiz_std/geometry.jidl";
record Goal { juiz_std.geometry.Pose2D pose; double tolerance = 0.1; }
```

Rust はクレート `juiz_std_types`、Python は pyjuiz に同梱の `juiz_std` パッケージに同じ型が入っています。

## ROS 2 の型を取り込む

`juiz idl import-ros2` (`juiz-idl import-ros2`) で ROS 2 の `.msg`・`.srv`・`.idl` を .jidl に変換できます。型ごとに `ros2/<パッケージ>/msg/<名前>.jidl` (名前空間 `ros2.<パッケージ>.msg`) を書き出すので、あとはふつうの JIDL として使えます。

```sh
source /opt/ros/humble/setup.bash   # 参照しているメッセージを AMENT_PREFIX_PATH から探す (-I <dir> でも足せる)
juiz idl import-ros2 -o idl my_msgs/msg/Status.msg my_msgs/srv/SetMode.srv
juiz-idl -I idl -g rust,python -o gen idl/ros2/my_msgs/msg/Status.jidl idl/ros2/my_msgs/srv/SetMode.jidl
```

- `std_msgs/Header`・`geometry_msgs/Pose`・`sensor_msgs/Imu` など、辞書の形が同じ標準メッセージは juiz_std の型に置き換えます (`--no-std-map` で置き換えない)。
- `uint8` や `string<=10`、固定長の配列などは近い型 (`int`・`string`・`array`) にし、範囲・長さは `@juiz.maximum(255)` のような属性で残します。属性は型で値を読むとき (呼び出し時の検査、Rust の `from_value`) に検査され、指紋には入りません。
- 定数 (`uint8 MODE_A=1`) は各言語の生成コードの定数 (Rust なら `Status::MODE_A`) になります。
- `.srv` は Request のフィールドを引数、`<名前>_Response` を戻り値にした `process` 宣言になります。

詳しくは仕様書 docs/spec/datatype.md の §25 を見てください。

## juiz の型を ROS 2 のメッセージに書き出す

`juiz idl export-ros2` (`juiz-idl export-ros2`) で、juiz の型を ROS 2 のメッセージのパッケージ (`<パッケージ>/package.xml`・`CMakeLists.txt`・`msg/<名前>.msg`) に書き出せます。ROS 2 ブローカー (juiz_ros2_broker) が juiz の Topic を出すときと同じ型になるので、ROS 2 の側の型付きのコードでそのまま読み書きできます。

```sh
juiz idl export-ros2 robot.jidl -o ros2_ws/src            # acme.robot.Status → acme_robot_msgs/msg/Status
juiz idl export-ros2 app-0.1.0.juizapp -o ros2_ws/src     # .juizapp の types/ から (juiz idl だけ)
juiz -s http://robot1:8000 idl export-ros2 --from-system -o ros2_ws/src   # 動いている juiz から (juiz idl だけ)
cd ros2_ws && colcon build
```

- 名前は `<名前空間の . を _ にしたもの>_msgs/msg/<型の名前>`。標準メッセージに置き換わる juiz_std の型 (`juiz_std.geometry.Twist` → `geometry_msgs/msg/Twist`) と、import-ros2 で取り込んだ型は書かずに依存にします。
- `-t <完全名>` で型を選べます。`--map`・`--rename`・`--no-std-map` はブローカーの対応表と同じにしてください。
- juiz の型を変えたら (既定値つきのフィールドを足すなど、juiz では互換な変更でも) 書き出し直してビルドし直します。
- `--services` を付けると、process・container_process の宣言 (`--from-system` なら動いている Process の型) から ROS 2 の service の型 (`srv/<名前>.srv`) も書きます。Request は引数を順に並べたもの、Response はフィールド `result` 1 つです (`add_two` → `juiz_srvs/srv/AddTwo`、`acme.robot.move_to` → `acme_robot_msgs/srv/MoveTo`)。ROS 2 ブローカーが Process を service として出すときと同じ型です (§17.4)。

詳しくは仕様書 docs/spec/ros2-broker.md の §7.9 を見てください。

## import の探し先とほかのパッケージの型

- `-I <dir>` (build.rs は `.import_dir(dir)`、環境変数 `JUIZ_IDL_PATH` も) で import の探し先を足せます。相対パス → 探し先 → 組み込みの型の順に探します。
- `--extern <名前空間>[=<Rust のパス>]` (build.rs は `.extern_path(名前空間, Rust のパス)`) を付けると、その名前空間の型を書き出さず、ほかのパッケージにあるものを参照します。

```rust
// build.rs。juiz_std の型は juiz_std_types のものを使う
fn main() {
    juiz_idl::build::configure()
        .extern_path("juiz_std", "::juiz_std_types::juiz_std")
        .compile(&["idl/my_robot.jidl"])
        .unwrap();
}
```

```sh
juiz-idl -g python --extern juiz_std -o gen idl/my_robot.jidl   # juiz_std は pyjuiz のものを使う
```

## 型パッケージを配る

自分の型を Rust のクレートとして配り、ほかのクレートの JIDL から使えるようにするには、.jidl をクレートに入れて `links` で場所を知らせます。

```toml
# my_types/Cargo.toml
[package]
name = "my_types"
links = "my_types"
```

```rust
// my_types/build.rs
fn main() {
    juiz_idl::build::compile(&["idl/my_robot.jidl"]).unwrap();
    juiz_idl::build::export_idl_dir("idl").unwrap(); // 依存するクレートに DEP_MY_TYPES_IDL_DIR を渡す
}
```

```rust
// 使う側の build.rs (my_types に直接依存する)
fn main() {
    juiz_idl::build::configure()
        .import_dir(std::env::var("DEP_MY_TYPES_IDL_DIR").unwrap())
        .extern_path("my_robot", "::my_types::my_robot")
        .compile(&["idl/car.jidl"]) // import idl "my_robot.jidl"; と書ける
        .unwrap();
}
```

PyPI・CMake・Hackage での配り方は [docs/spec/datatype.md](https://github.com/OpenJUIZ/juiz/blob/main/docs/spec/datatype.md) の §24 にあります。

## ライセンス

MIT または Apache-2.0 のどちらか (デュアルライセンス)。
