//! Topic を juiz の外 (ROS 2 など) とやり取りする口 (docs/spec/broker-plugin-abi.md §16.4、issue #667)
//!
//! C ABI のブローカーの Topic の口 (`juiz_core::cabi`) が実装する。Topic はここの trait だけを知る。

use std::sync::Arc;

use juiz_sdk::types::TypeSchema;

use super::TopicPtr;
use crate::prelude::*;

/// Topic の値を juiz の外へ書くもの。Topic に足しておくと、Topic の関数が値を受けるたびに
/// [`ExternalTopicWriter::write`] が呼ばれる (ほかの System から転送されてきた値と、この口が取り込んだ値は除く)
pub trait ExternalTopicWriter: Send + Sync {
    /// 口の鍵 (ブローカーの ID、`<type_name>://<name>`)。取り込んだ値を書き戻さないために比べる
    fn key(&self) -> &str;
    /// 値を 1 つ書く。Topic の関数のスレッド (EC など) から呼ばれるので待たずに戻る。失敗は自分でログに出す
    fn write(&self, topic: &str, value: &CapsulePtr);
}

/// System に登録する Topic の口。この System の Process が Topic に publish を始めたときに知らされる
pub trait TopicPort: Send + Sync {
    /// 口の鍵 (ブローカーの ID)
    fn key(&self) -> &str;
    /// ブローカーが止まった後なら true。止まった口はもう知らされない
    fn is_closed(&self) -> bool;
    /// この System の Process が topic に publish を始めた。schema はその Process の戻り値の型。
    /// CoreBroker のロックの中で呼ばれる
    fn on_publish(&self, topic: &TopicPtr, schema: Option<&TypeSchema>);
    /// 取り込んだ Topic とその型 (型の登録所に載せる、§16.6)
    fn imported_types(&self) -> Vec<(String, TypeSchema)>;
}

/// 止まった口を外し、残りに知らせる
pub(crate) fn notify_publish(ports: &mut Vec<Arc<dyn TopicPort>>, topic: &TopicPtr, schema: Option<&TypeSchema>) {
    ports.retain(|p| !p.is_closed());
    for p in ports.iter() {
        p.on_publish(topic, schema);
    }
}
