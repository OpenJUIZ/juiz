//! 登録所の単体テストで使う Factory と登録所 (System を起動しない)

use std::sync::Arc;

use super::ContainerRegistry;
use crate::prelude::*;

fn int_arg(args: &CapsuleMap, name: &str) -> JuizResult<i64> {
    args.get(name)?.lock_as_value(|v| v.as_i64().unwrap_or(0))
}

/// `arg1` (既定 1) に 1 を足す Process の Factory。最後の出力を覚える
pub(crate) fn increment_factory(type_name: &str) -> ProcessFactoryPtr {
    process_factory_create_from_trait(
        ProcessManifest::new(type_name)
            .use_memo(true)
            .add_int_arg("arg1", "input", 1),
        |args: CapsuleMap| Ok(jvalue!(int_arg(&args, "arg1")? + 1).into()),
    )
    .unwrap()
}

/// 所属する Container の名前を返す ContainerProcess の Factory
pub(crate) fn container_name_factory(type_name: &str) -> ContainerProcessFactoryPtr {
    container_process_factory_create(
        ProcessManifest::new(type_name),
        Arc::new(|c: ContainerPtr, _args: CapsuleMap| Ok(jvalue!(c.identifier().name).into())),
    )
    .unwrap()
}

/// Frame (Factory の要らない組み込みの Container) だけを持つ登録所
pub(crate) fn frame_registry(names: &[&str]) -> ContainerRegistry {
    let mut r = ContainerRegistry::new();
    for n in names {
        r.create_frame(n, &CapsuleMap::new()).unwrap();
    }
    r
}

pub(crate) use crate::processes::process_factory_create_from_trait;
