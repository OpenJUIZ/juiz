mod any_process;
mod broker;
mod composite;
mod connection;
mod container;
mod container_process;
mod ec;
mod naming;
mod process;
mod system;
mod topic;
mod transformations;
mod types;

use std::collections::HashMap;

use super::super::core_broker::CoreBrokerPtr;
use super::api::{self, ApiSpec, CrudOp};
use crate::prelude::*;

/// list で返す識別子のうち core を指すものを、呼び出しに使われたブローカー (http なら host:port) を指す形に書き換える。
///
/// HTTP などから呼ばれたときだけ accessed_broker_* が付くので、それ以外 (メッセンジャー系など) では書き換えない (issue #36)。
/// process / container / container_process の list でそろえる (issue #112)。
pub(crate) fn rewrite_to_accessed_broker(
    args: &CapsuleMap,
    broker_name: &mut String,
    broker_type_name: &mut String,
) {
    if let (Some(name), Some(type_name)) = (
        args.get_param("accessed_broker_name"),
        args.get_param("accessed_broker_type"),
    ) {
        if broker_name == "core" && broker_type_name == "core" {
            *broker_name = name.clone();
            *broker_type_name = type_name.clone();
        }
    }
}

/// list の `namespace` パラメータで絞り込む (issue #150)。
///
/// HTTP はクエリ `?namespace=robot1`、QMP などは param の `namespace`。指定したネームスペースとその下が残る。
/// 無い・空・`/` なら絞り込まない。不正なネームスペースはエラー。
pub(crate) struct NamespaceFilter(Option<String>);

impl NamespaceFilter {
    pub(crate) fn from_args(args: &CapsuleMap) -> JuizResult<Self> {
        let Some(ns) = args.get_param("namespace") else {
            return Ok(NamespaceFilter(None));
        };
        let ns = ns.strip_prefix('/').unwrap_or(ns);
        if ns.is_empty() {
            return Ok(NamespaceFilter(None));
        }
        juiz_sdk::identifier::validate_namespace(ns)?;
        Ok(NamespaceFilter(Some(ns.to_owned())))
    }

    pub(crate) fn is_active(&self) -> bool {
        self.0.is_some()
    }

    pub(crate) fn matches(&self, namespace: &str) -> bool {
        match &self.0 {
            None => true,
            Some(filter) => juiz_sdk::identifier::is_in_namespace(namespace, filter),
        }
    }
}

pub type CBFnType = fn(CoreBrokerPtr, CapsuleMap) -> JuizResult<CapsulePtr>;
pub type CallbackContainerType = HashMap<&'static str, CBFnType>;
pub type ClassCallbackContainerType = HashMap<&'static str, CallbackContainerType>;

/// サーバー側の受け口。CRUD の種類ごとに「クラス名 → 関数名 → コールバック」を持つ。
///
/// 受け口は [`api`] の表の行に結び付けて登録する ([`CallbackTable::on`])。
/// クラス名・関数名・種類は表から取るので、ここでは文字列を書かない (issue #746)
#[derive(Default)]
pub(crate) struct CallbackTable {
    pub(crate) create: ClassCallbackContainerType,
    pub(crate) read: ClassCallbackContainerType,
    pub(crate) update: ClassCallbackContainerType,
    pub(crate) delete: ClassCallbackContainerType,
}

impl CallbackTable {
    /// 表の行 `api` の受け口として `cb` を登録する。同じ行を 2 回登録したら panic (作りの誤り)
    pub(crate) fn on(&mut self, api: &'static ApiSpec, cb: CBFnType) {
        let prev = self
            .container_mut(api.op)
            .entry(api.class)
            .or_default()
            .insert(api.function, cb);
        assert!(prev.is_none(), "{} is registered twice", api.path());
    }

    pub(crate) fn container(&self, op: CrudOp) -> &ClassCallbackContainerType {
        match op {
            CrudOp::Create => &self.create,
            CrudOp::Read => &self.read,
            CrudOp::Update => &self.update,
            CrudOp::Delete => &self.delete,
        }
    }

    fn container_mut(&mut self, op: CrudOp) -> &mut ClassCallbackContainerType {
        match op {
            CrudOp::Create => &mut self.create,
            CrudOp::Read => &mut self.read,
            CrudOp::Update => &mut self.update,
            CrudOp::Delete => &mut self.delete,
        }
    }

    /// `*/profile` の古い名前 `*/profile_full` を同じ関数で受ける (docs/spec/manifest-profile.md §7 の 3)。
    ///
    /// 古い版の juiz・pyjuiz・管理画面が `*/profile_full` を呼ぶので、消す issue で決めるまで残す。
    fn add_profile_full_aliases(&mut self) {
        for cbs in self.read.values_mut() {
            if let Some(cb) = cbs.get("profile").copied() {
                cbs.insert(api::LEGACY_PROFILE_FUNCTION, cb);
            }
        }
    }
}

/// CRUDBroker の受け口をすべて登録した表
pub(crate) fn callback_table() -> CallbackTable {
    let mut t = CallbackTable::default();

    system::register_read(&mut t);
    system::register_update(&mut t);

    process::register_create(&mut t);
    process::register_read(&mut t);
    process::register_update(&mut t);
    process::register_delete(&mut t);

    container::register_create(&mut t);
    container::register_read(&mut t);
    container::register_delete(&mut t);

    container_process::register_create(&mut t);
    container_process::register_read(&mut t);
    container_process::register_update(&mut t);
    container_process::register_delete(&mut t);

    // Process と ContainerProcess をまとめたもの
    any_process::register_read(&mut t);

    broker::register_read(&mut t);

    ec::register_create(&mut t);
    ec::register_read(&mut t);
    ec::register_update(&mut t);
    ec::register_delete(&mut t);

    topic::register_read(&mut t);
    topic::register_update(&mut t);

    connection::register_create(&mut t);
    connection::register_read(&mut t);
    connection::register_delete(&mut t);

    // 実行中の Composite の定義 (issue #171)
    composite::register_create(&mut t);
    composite::register_container_create(&mut t);
    composite::register_read(&mut t);
    composite::register_delete(&mut t);

    // 型の登録所 (issue #193)
    types::register_read(&mut t);

    // ネーミングサービス (docs/spec/naming.md §9.4、issue #618)
    naming::register_read(&mut t);

    // Transformations (issue #370)。container/pose などもここ
    transformations::register_container_read(&mut t);
    transformations::register_container_update(&mut t);
    transformations::register_transform_create(&mut t);
    transformations::register_transform_read(&mut t);
    transformations::register_transform_update(&mut t);
    transformations::register_transform_delete(&mut t);
    transformations::register_anchor_read(&mut t);
    transformations::register_anchor_update(&mut t);
    transformations::register_transformations_read(&mut t);
    transformations::register_pose_listener_create(&mut t);
    transformations::register_pose_listener_read(&mut t);
    transformations::register_pose_listener_delete(&mut t);

    t.add_profile_full_aliases();
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn registered(t: &CallbackTable) -> BTreeSet<(CrudOp, String, String)> {
        let mut set = BTreeSet::new();
        for op in [CrudOp::Create, CrudOp::Read, CrudOp::Update, CrudOp::Delete] {
            for (class, cbs) in t.container(op) {
                for function in cbs.keys() {
                    if *function == api::LEGACY_PROFILE_FUNCTION {
                        continue;
                    }
                    set.insert((op, class.to_string(), function.to_string()));
                }
            }
        }
        set
    }

    /// 表の行とサーバーの受け口が 1 対 1 (issue #746)
    #[test]
    fn every_api_has_exactly_one_callback() {
        let t = callback_table();
        let table: BTreeSet<(CrudOp, String, String)> = api::ALL
            .iter()
            .map(|a| (a.op, a.class.to_owned(), a.function.to_owned()))
            .collect();
        assert_eq!(registered(&t), table);
    }

    #[test]
    fn profile_full_is_alias_of_profile() {
        let t = callback_table();
        for (class, cbs) in &t.read {
            assert_eq!(
                cbs.contains_key("profile"),
                cbs.contains_key(api::LEGACY_PROFILE_FUNCTION),
                "{class}"
            );
        }
    }
}
