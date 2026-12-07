# 0.12.0 の juiz_sdk の分割

juiz 本体のリファクタリング(issue #742)の Step 10(#753)で、juiz_sdk から「ホスト(juiz_core)だけが使う部品」を juiz_core へ移しました。juiz_sdk には、プラグインを書く人が使うもの(マクロ、`Capsule` などの値、manifest・profile、識別子、型、`ContainerImpl`、C ABI のグルー)だけを残します。

C ABI・ワイヤ形式・conf のキー・CLI・pyjuiz は変えていません。C ABI で読み込む Rust プラグイン(既定)は、作り直さなくてもそのまま読めます。

## 仕分け

### 作者向け(juiz_sdk に残す)

| モジュール | 中身 | 残す理由 |
|---|---|---|
| `prelude`・マクロ(`juiz_process` など) | 作者が `use juiz_sdk::prelude::*;` で使うもの | 作者向け |
| `value` | `Capsule`・`CapsuleMap`・`CapsulePtr`・`Value` まわり | 関数の引数・戻り値 |
| `manifests`・`identifier`・`types`・`result`・`geometry`・`utils` | manifest・profile・識別子・型・エラー・幾何 | 作者もホストも使う「データ」 |
| `connections` | `ConnectionManifest`・`ConnectionProfile`・`ConnectionType` | データ(トレイトは移した) |
| `containers` | `Container` トレイト(Container 自身のことだけ)・`ContainerImpl`・`SharedContainer`・`share_container`・`ContainerTypeInfo` | ContainerProcess の関数が `&mut ContainerImpl<T>` を受け取る。Rust ABI のダウンキャスト(#613)も juiz_sdk の中でする |
| `transformations` | `ContainerPoseHandle`・`PoseState` など | `ContainerImpl::pose` などが使う |
| `factory` | `ProcessFactoryStruct`・`ContainerFactoryStruct`・`ContainerProcessFactoryStruct` と作る関数 | マクロが作る Rust ABI の入口(`abi: rust`)とホストに直接リンクする定義が使う |
| `cabi`(`cabi::host` を含む) | Rust プラグインの C ABI の構造体とプラグイン側のグルー。`cabi::host` はプラグインの入口を確かめる試験の道具 | 作者向け(`cabi::host` は作者がプラグインの入口を System なしで試すのに使える) |
| `broker_cabi` | ブローカーのプラグインの C ABI とプラグイン側のグルー(`BrokerPlugin`・`export_broker_plugin!` など) | ブローカーの作者向け |
| `frame`・`build_info` | JZF1 フレーム・ビルド情報 | グルーが使う |

### ホスト向け(juiz_core へ移した)

| 0.11 までの場所 | 0.12.0 からの場所 |
|---|---|
| `juiz_sdk::processes::Process`・`ProcessPtr`・`ProcessBodyFunctionType`・`ProcessBodyFunctionTrait` | `juiz_core::prelude::*`(定義は `juiz_core` の `processes`) |
| `juiz_sdk::connections::Connection`・`SourceConnection`・`DestinationConnection` | `juiz_core::prelude::*` |
| `juiz_sdk::containers::ContainerPtr` | `juiz_core::prelude::ContainerPtr` |
| `juiz_sdk::factory::ContainerStackFactoryStruct`・`container_stack_factory`・`bind_container_stack_constructor` | `juiz_core::prelude::ContainerStackFactoryStruct`・`container_stack_factory`(関数が親の `ContainerPtr` を受け取るため) |
| `juiz_sdk::object::JuizObject`・`JuizObjectClass`・`JuizObjectCoreHolder`・`ObjectCore` | `juiz_core::prelude::*` |
| `juiz_sdk::broker_cabi::host`(`BrokerEntry`・`RunningServer`・`Client`・`EchoHandler` など) | `juiz_core::cabi_host` |

`juiz_sdk::prelude` からは `Connection`・`SourceConnection`・`DestinationConnection`・`ContainerPtr`・`container_stack_factory`・`ContainerStackFactoryStruct`・`JuizObject`・`JuizObjectClass`・`JuizObjectCoreHolder`・`ObjectCore` が無くなりました。`juiz_core::prelude::*` は juiz_sdk の prelude も再公開しているので、`juiz_core::prelude::*` を使うコードは書き換え不要です。

計画では「旧パスは 1 minor の間 deprecated の re-export で残す」としていましたが、juiz_core は juiz_sdk に依存しているので、juiz_sdk から juiz_core のものを再公開できません(依存が循環する)。旧パスは 0.12.0 で無くなります。

## 振る舞いの変わったところ

- **ContainerProcess の一覧は `ContainerPtr` が持つ。** 0.11 までは `Container` トレイト(`ContainerImpl`)が `process`・`processes`・`register_process`・`purge_process`・`clear` を持っていました。`ProcessPtr` はホストだけの型なので、一覧を juiz_core の `ContainerPtr` へ移しました。`ContainerPtr` を clone しても同じ一覧を指します。`clear` は `ContainerPtr::clear_processes` になりました。別 System の Container の代理(`ContainerProxy`)には、これまでどおり登録できません(エラー)。
- **`ContainerImpl` は親の Container を持たない。** `ContainerImpl::new_with_parent` と、どこからも読まれていなかった `parent_container` を消しました。コンテナスタックで親を使うときは、例(`example_container_stack`)のように自分の状態に持ちます。
- **Rust ABI のファクトリの形。** `ContainerFactoryStruct` の関数は `SharedContainer`(`Arc<RwLock<dyn Container>>`)を返し、`ContainerProcessFactoryStruct` の関数は `&SharedContainer` を受け取ります(0.11 まではどちらも `ContainerPtr`)。ホストは `container_factory_from_struct`・`container_process_factory_from_struct` で Factory にします。Rust ABI(`abi: rust`)のプラグインは、もともと juiz と同じ juiz_sdk でビルドする必要があるので、0.12.0 では作り直してください。C ABI(既定)のプラグインは影響を受けません。

## 依存

juiz_sdk の依存で要らなくなるものはありませんでした(`mopa` は `Container` のダウンキャストにまだ使う)。juiz_core に `mopa` を足しました(`Process` のダウンキャスト)。

## 使う側で直すところ

- `juiz_sdk::processes::…`・`juiz_sdk::object::…`・`juiz_sdk::broker_cabi::host::…` を名前で書いているコードは、上の表の新しい場所に変えます。外のリポジトリでは、juiz_zenoh_broker・juiz_qmp_broker のベンチ(`tests/broker/bench/image_transfer.rs`)が `juiz_sdk::processes::ProcessBodyFunctionType` を使っています(`juiz_core::prelude::ProcessBodyFunctionType` に変える)。
- `container.lock()?.process(..)` などは `container.process(..)` に、`container.lock_mut()?.clear()` は `container.clear_processes()` に変えます。
