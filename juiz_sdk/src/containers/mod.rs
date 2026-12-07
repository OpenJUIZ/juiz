//! コンテナに関する機能の宣言パッケージ
//!

pub mod container;
pub mod container_impl;

pub use container::{share_container, Container, ContainerTypeInfo, SharedContainer};
pub(crate) use container::sealed;
pub use container_impl::ContainerImpl;
