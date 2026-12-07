//! テストの道具 (feature `testing`、既定オフ、#750)。
//!
//! - [`TestSystem`]: conf の JSON を書かずに System を組む builder。HTTP ブローカーはポート 0 で起動する
//! - [`SystemTestExt`]: 起動した System から実際のポート・住所を取り出す
//! - [`wait_until`] など: `thread::sleep` の代わりに「条件が成り立つまで待つ (上限つき)」
//!
//! juiz_core 自身の tests と、juiz_app・ブローカーのクレートのテストが dev-dependencies で使う。
//! 製品のコードからは使わない。

mod builder;
mod wait;

pub use builder::{SystemTestExt, TestSystem};
pub use wait::{assert_stays, try_wait_until, wait_for, wait_ok, wait_until, TIMEOUT};
