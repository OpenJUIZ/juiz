//! サブコマンドの結果を文字列にする関数のうち、いくつものサブコマンドで使うもの (issue #752)。
//!
//! - `list`: 一覧の絞り込みと表 (`process list`・`container list`・`ec list` など)
//! - `composition`: Composite の式の木と CompositeContainer のスロット (`list --long`・`info`・`composite`)
//!
//! 1 つのサブコマンドだけで使う表示は、そのサブコマンドの中 (`commands/`) に置く。

pub(crate) mod composition;
pub(crate) mod list;
