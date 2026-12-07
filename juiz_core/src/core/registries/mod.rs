//! 機能ごとの登録所 (issue #749)。
//!
//! [`CoreWorker`](super::CoreWorker) が持っていた Process・ContainerProcess・Container・EC・Topic の出し入れと、
//! Composite・接続の扱いを、ここに分けて置く。どれも System を起動しなくても作れて、単体で試せる。
//! ブローカーの名前解決・Transformations・3D モデル・C ABI のブローカーへの知らせなど、
//! 登録所をまたぐ仕事は `CoreWorker` が登録所を束ねて行う。

pub(crate) mod composites;
pub(crate) mod connections;
mod containers;
mod ecs;
mod processes;
mod topics;

pub use containers::ContainerRegistry;
pub use ecs::EcRegistry;
pub use processes::{ContainerProcessRegistry, ProcessRegistry};
pub use topics::TopicRegistry;

#[cfg(test)]
pub(crate) mod testing;
