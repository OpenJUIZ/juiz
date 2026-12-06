//! CRUD ブローカーの API の対応表 (issue #746)。
//!
//! 1 つの API を「クラス名・関数名・CRUD の種類・パラメータ・引数・戻り値の型」で 1 行に書く。
//! クライアント側 (`CRUDBrokerProxyHolder`) は要求を送るときに、サーバー側
//! (`crud_callback_container`) は受け口を登録するときに、この表の定数を使う。
//! クラス名・関数名・種類の文字列を書くのはこの表だけにする。
//!
//! - **パラメータ** (`params`): `HashMap<String, String>` で送る値 (HTTP ならクエリ)。
//!   ブローカーが足す [`COMMON_PARAMS`] は書かない。
//! - **引数** (`args`): 本体で送る値 (create は `Value`、update は `CapsuleMap`)。
//!   `*` は「呼び出しの引数をそのまま全部」の意味 (process/call など)。
//! - **戻り値**: 応答のカプセルの中身の型。説明のためだけの文字列。
//!
//! 新しい API を足すときは、ここに 1 行足してから、クライアントとサーバーの両方で定数を使う。
//! 表とサーバーの受け口が 1 対 1 であることは、このモジュールのテストで確かめる。

/// CRUD の種類。ワイヤ上の `method_name` (`create` / `read` / `update` / `delete`) に当たる
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum CrudOp {
    Create,
    Read,
    Update,
    Delete,
}

impl CrudOp {
    /// ワイヤ上の名前
    #[allow(dead_code)]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            CrudOp::Create => "create",
            CrudOp::Read => "read",
            CrudOp::Update => "update",
            CrudOp::Delete => "delete",
        }
    }
}

/// 表の 1 行 (API 1 件)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ApiSpec {
    pub op: CrudOp,
    pub class: &'static str,
    pub function: &'static str,
    /// パラメータ (クエリ) の名前。省略できるものも含む
    pub params: &'static [&'static str],
    /// 本体の引数の名前。`*` は呼び出しの引数をそのまま全部
    pub args: &'static [&'static str],
    /// 応答の中身の型 (説明)
    #[allow(dead_code)]
    pub returns: &'static str,
}

impl ApiSpec {
    /// `class/function` の形 (ログ・エラー用)
    #[allow(dead_code)]
    pub(crate) fn path(&self) -> String {
        format!("{}/{}", self.class, self.function)
    }

    /// パラメータの名前が表にあるか。[`COMMON_PARAMS`] も認める
    pub(crate) fn accepts_param(&self, name: &str) -> bool {
        self.params.contains(&name) || COMMON_PARAMS.contains(&name)
    }
}

/// どの API にも付きうるパラメータ。ブローカーや経路をたどる仕組みが足す
pub(crate) const COMMON_PARAMS: &[&str] = &[
    // 再帰の一覧で通ってきた System (issue #559)
    "via",
    // 呼び出しに使われたブローカー (HTTP などが足す、issue #36・#112)
    "accessed_broker_id",
    "accessed_broker_type",
    "accessed_broker_name",
    // 要求元のアドレス (HTTP・IPC が足す)
    "requesting_host_addr",
];

/// `*/profile` の古い名前。古い juiz・pyjuiz・管理画面が呼ぶ
/// (docs/spec/manifest-profile.md §7 の 3・4)
pub(crate) const LEGACY_PROFILE_FUNCTION: &str = "profile_full";

macro_rules! crud_api {
    ($(
        $(#[$meta:meta])*
        $name:ident = $op:ident $class:literal / $function:literal {
            params: [$($param:literal),* $(,)?],
            args: [$($arg:literal),* $(,)?],
            returns: $returns:literal $(,)?
        };
    )*) => {
        $(
            $(#[$meta])*
            pub(crate) const $name: ApiSpec = ApiSpec {
                op: CrudOp::$op,
                class: $class,
                function: $function,
                params: &[$($param),*],
                args: &[$($arg),*],
                returns: $returns,
            };
        )*
        /// 表のすべての行
        #[allow(dead_code)]
        pub(crate) const ALL: &[ApiSpec] = &[$($name),*];
    };
}

crud_api! {
    // ---- system ----
    /// `recursive=true` でつながった System も入れ子に
    SYSTEM_PROFILE = Read "system" / "profile" {
        params: ["recursive"], args: [], returns: "Value (System の profile)" };
    /// つながった System の木 (UUID だけ、issue #559)
    SYSTEM_WALK = Read "system" / "walk" {
        params: [], args: [], returns: "Value" };
    SYSTEM_UUID = Read "system" / "uuid" {
        params: [], args: [], returns: "String" };
    /// `path` が無ければ `.` (issue #757)
    SYSTEM_FILESYSTEM_LIST = Read "system" / "filesystem_list" {
        params: ["path"], args: [], returns: "Value ({path, is_dir} の配列)" };
    SYSTEM_ADD_SUBSYSTEM = Update "system" / "add_subsystem" {
        params: [], args: ["profile"], returns: "Value" };
    SYSTEM_ADD_MASTERSYSTEM = Update "system" / "add_mastersystem" {
        params: [], args: ["profile"], returns: "Value" };
    SYSTEM_REMOVE_SUBSYSTEM = Update "system" / "remove_subsystem" {
        params: [], args: ["uuid"], returns: "Value" };
    SYSTEM_LOAD_PROCESS = Update "system" / "load_process" {
        params: [], args: ["language", "filepath"], returns: "Value" };
    SYSTEM_LOAD_CONTAINER = Update "system" / "load_container" {
        params: [], args: ["language", "filepath"], returns: "Value" };
    SYSTEM_LOAD_CONTAINER_PROCESS = Update "system" / "load_container_process" {
        params: [], args: ["language", "filepath"], returns: "Value" };
    SYSTEM_LOAD_COMPONENT = Update "system" / "load_component" {
        params: [], args: ["language", "filepath"], returns: "ComponentManifest" };

    // ---- process ----
    PROCESS_CREATE = Create "process" / "create" {
        params: [], args: ["__manifest__"], returns: "ProcessProfile" };
    PROCESS_PROFILE = Read "process" / "profile" {
        params: ["identifier"], args: [], returns: "ProcessProfile" };
    /// サーバーだけ (CRUDBrokerProxy からは呼ばない)
    PROCESS_IS_IN_CHARGE = Read "process" / "is_in_charge" {
        params: ["identifier"], args: [], returns: "bool" };
    PROCESS_LIST = Read "process" / "list" {
        params: ["recursive", "namespace"], args: [], returns: "Vec<ProcessIdentifier>" };
    PROCESS_OPENAPI_SPEC = Read "process" / "openapi_spec" {
        params: ["identifier"], args: [], returns: "Value" };
    PROCESS_CALL = Update "process" / "call" {
        params: ["identifier"], args: ["*"], returns: "CapsulePtr (出力)" };
    PROCESS_CALL_PARTIAL = Update "process" / "call_partial" {
        params: ["identifier"], args: ["*"], returns: "CapsulePtr (出力)" };
    PROCESS_EXECUTE = Update "process" / "execute" {
        params: ["identifier"], args: [], returns: "CapsulePtr (出力)" };
    PROCESS_P_APPLY = Update "process" / "p_apply" {
        params: ["identifier"], args: ["arg_name", "value"], returns: "CapsulePtr" };
    /// 引数は ConnectionManifest の各キー
    PROCESS_TRY_CONNECT_TO = Update "process" / "try_connect_to" {
        params: [], args: ["*"], returns: "ConnectionProfile" };
    /// 引数は ConnectionManifest の各キー
    PROCESS_NOTIFY_CONNECTED_FROM = Update "process" / "notify_connected_from" {
        params: [], args: ["*"], returns: "ConnectionProfile" };
    PROCESS_PUSH_BY = Update "process" / "push_by" {
        params: ["identifier"], args: ["arg_name", "value"], returns: "CapsulePtr" };
    PROCESS_DESTROY = Delete "process" / "destroy" {
        params: ["identifier"], args: [], returns: "ProcessProfile" };

    // ---- container ----
    /// 引数は `__manifest__` と、Container の生成関数に渡す残り
    CONTAINER_CREATE = Create "container" / "create" {
        params: [], args: ["__manifest__", "*"], returns: "ContainerProfile" };
    CONTAINER_PROFILE = Read "container" / "profile" {
        params: ["identifier"], args: [], returns: "ContainerProfile" };
    CONTAINER_MODEL_INFO = Read "container" / "model_info" {
        params: ["identifier"], args: [], returns: "Value" };
    CONTAINER_MODEL = Read "container" / "model" {
        params: ["identifier"], args: [], returns: "Value" };
    CONTAINER_LIST = Read "container" / "list" {
        params: ["recursive", "namespace"], args: [], returns: "Vec<ContainerIdentifier>" };
    CONTAINER_SET_MODEL = Update "container" / "set_model" {
        params: ["identifier"], args: ["model"], returns: "Value" };
    CONTAINER_DESTROY = Delete "container" / "destroy" {
        params: ["identifier"], args: [], returns: "ContainerProfile" };
    /// Transformations (issue #370)。reference などは引数でもよい
    CONTAINER_POSE = Read "container" / "pose" {
        params: ["identifier", "reference", "reference_system"], args: [], returns: "PoseStamped" };
    CONTAINER_POSE_STATE = Read "container" / "pose_state" {
        params: ["identifier", "since", "system", "subscriber", "destination", "timeout"],
        args: [], returns: "Value" };
    CONTAINER_SET_POSE = Update "container" / "set_pose" {
        params: ["identifier", "reference", "reference_system"], args: ["reference", "pose"],
        returns: "PoseStamped" };

    // ---- container_process ----
    /// identifier は Container の ID
    CONTAINER_PROCESS_CREATE = Create "container_process" / "create" {
        params: ["identifier"], args: ["__manifest__"], returns: "ProcessProfile" };
    CONTAINER_PROCESS_PROFILE = Read "container_process" / "profile" {
        params: ["identifier"], args: [], returns: "ProcessProfile" };
    CONTAINER_PROCESS_LIST = Read "container_process" / "list" {
        params: ["recursive", "namespace"], args: [], returns: "Vec<ProcessIdentifier>" };
    CONTAINER_PROCESS_OPENAPI_SPEC = Read "container_process" / "openapi_spec" {
        params: ["identifier"], args: [], returns: "Value" };
    CONTAINER_PROCESS_CALL = Update "container_process" / "call" {
        params: ["identifier"], args: ["*"], returns: "CapsulePtr (出力)" };
    CONTAINER_PROCESS_CALL_PARTIAL = Update "container_process" / "call_partial" {
        params: ["identifier"], args: ["*"], returns: "CapsulePtr (出力)" };
    CONTAINER_PROCESS_EXECUTE = Update "container_process" / "execute" {
        params: ["identifier"], args: [], returns: "CapsulePtr (出力)" };
    CONTAINER_PROCESS_P_APPLY = Update "container_process" / "p_apply" {
        params: ["identifier"], args: ["arg_name", "value"], returns: "CapsulePtr" };
    CONTAINER_PROCESS_DESTROY = Delete "container_process" / "destroy" {
        params: ["identifier"], args: [], returns: "ProcessProfile" };

    // ---- any_process (Process と ContainerProcess をまとめたもの、issue #112) ----
    /// サーバーだけ (HTTP の /api/any_process から)
    ANY_PROCESS_PROFILE = Read "any_process" / "profile" {
        params: ["identifier"], args: [], returns: "ProcessProfile" };
    /// サーバーだけ (HTTP の /api/any_process から)
    ANY_PROCESS_LIST = Read "any_process" / "list" {
        params: ["recursive", "namespace"], args: [], returns: "Vec<ProcessIdentifier>" };

    // ---- broker ----
    BROKER_PROFILE = Read "broker" / "profile" {
        params: ["identifier"], args: [], returns: "BrokerProfile" };
    BROKER_LIST = Read "broker" / "list" {
        params: ["recursive"], args: [], returns: "Vec<String>" };

    // ---- execution_context ----
    EC_CREATE = Create "execution_context" / "create" {
        params: [], args: ["__manifest__"], returns: "Value" };
    EC_PROFILE = Read "execution_context" / "profile" {
        params: ["identifier"], args: [], returns: "Value" };
    EC_LIST = Read "execution_context" / "list" {
        params: ["recursive", "namespace"], args: [], returns: "Vec<String>" };
    EC_GET_STATE = Read "execution_context" / "get_state" {
        params: ["identifier"], args: [], returns: "Value" };
    EC_START = Update "execution_context" / "start" {
        params: ["identifier"], args: [], returns: "Value" };
    EC_STOP = Update "execution_context" / "stop" {
        params: ["identifier"], args: [], returns: "Value" };
    EC_DESTROY = Delete "execution_context" / "destroy" {
        params: ["identifier"], args: [], returns: "Value" };

    // ---- topic ----
    TOPIC_LIST = Read "topic" / "list" {
        params: ["recursive"], args: [], returns: "Vec<TopicIdentifier>" };
    /// 共有メモリ (IPC) の push も同じ行 (`CRUDBrokerProxy::topic_push_shared`)
    TOPIC_PUSH = Update "topic" / "push" {
        params: ["topic_name", "system_uuid"], args: ["input"], returns: "() (空のカプセル)" };
    TOPIC_REQUEST_SUBSCRIBE = Update "topic" / "request_subscribe" {
        params: ["topic_name", "system_uuid"], args: [], returns: "Value" };
    TOPIC_REQUEST_PUBLISH = Update "topic" / "request_publish" {
        params: ["topic_name", "system_uuid"], args: [], returns: "Value" };

    // ---- connection ----
    CONNECTION_CREATE = Create "connection" / "create" {
        params: [], args: ["__manifest__"], returns: "ConnectionProfile" };
    CONNECTION_PROFILE = Read "connection" / "profile" {
        params: ["identifier"], args: [], returns: "ConnectionProfile" };
    CONNECTION_LIST = Read "connection" / "list" {
        params: ["recursive"], args: [], returns: "Vec<String>" };
    CONNECTION_DESTROY = Delete "connection" / "destroy" {
        params: ["identifier"], args: [], returns: "ConnectionProfile" };

    // ---- composite (issue #171) ----
    COMPOSITE_CREATE = Create "composite" / "create" {
        params: [], args: ["__manifest__"], returns: "ProcessManifest" };
    COMPOSITE_LIST = Read "composite" / "list" {
        params: [], args: [], returns: "Vec<String>" };
    /// identifier は型名
    COMPOSITE_PROFILE = Read "composite" / "profile" {
        params: ["identifier"], args: [], returns: "ProcessManifest" };
    COMPOSITE_DESTROY = Delete "composite" / "destroy" {
        params: ["identifier"], args: [], returns: "ProcessManifest" };
    COMPOSITE_CONTAINER_CREATE = Create "composite_container" / "create" {
        params: [], args: ["__manifest__"], returns: "ContainerProfile" };

    // ---- type (issue #193) ----
    TYPE_LIST = Read "type" / "list" {
        params: [], args: [], returns: "Vec<TypeEntry>" };
    TYPE_SCHEMA = Read "type" / "schema" {
        params: ["identifier"], args: [], returns: "TypeSchema" };

    // ---- naming (docs/spec/naming.md §9.4、issue #618) ----
    /// サーバーだけ (HTTP の /api/naming から)
    NAMING_LIST = Read "naming" / "list" {
        params: ["check", "lan", "connected"], args: [], returns: "Value" };
    /// サーバーだけ (HTTP の /api/naming から)
    NAMING_RESOLVE = Read "naming" / "resolve" {
        params: ["name", "lan"], args: [], returns: "Value" };

    // ---- Transformations (issue #370) ----
    /// 値はパラメータでも `__manifest__` でもよい
    TRANSFORM_CREATE = Create "transform" / "create" {
        params: ["source", "destination", "translation", "rotation", "rate", "timeout", "source_system"],
        args: ["__manifest__"], returns: "Value" };
    TRANSFORM_LIST = Read "transform" / "list" {
        params: [], args: [], returns: "Vec<String>" };
    TRANSFORM_PROFILE = Read "transform" / "profile" {
        params: ["identifier", "source_system"], args: [], returns: "Value" };
    TRANSFORM_UPDATE = Update "transform" / "update" {
        params: ["identifier", "source_system"], args: ["translation", "rotation"], returns: "Value" };
    TRANSFORM_DESTROY = Delete "transform" / "destroy" {
        params: ["identifier", "source_system"], args: [], returns: "Value" };
    ANCHOR_LIST = Read "anchor" / "list" {
        params: [], args: [], returns: "Vec<String>" };
    ANCHOR_UPDATE = Update "anchor" / "update" {
        params: ["identifier"], args: [], returns: "Value" };
    /// `anchor` が無ければ `identifier`
    TRANSFORMATIONS_TREE = Read "transformations" / "tree" {
        params: ["anchor", "identifier"], args: [], returns: "Value" };
    /// 値はパラメータでも `__manifest__` でもよい
    POSE_LISTENER_CREATE = Create "pose_listener" / "create" {
        params: ["container", "process", "arg", "reference", "on_update", "initial"],
        args: ["__manifest__"], returns: "Value" };
    POSE_LISTENER_LIST = Read "pose_listener" / "list" {
        params: [], args: [], returns: "Vec<String>" };
    POSE_LISTENER_PROFILE = Read "pose_listener" / "profile" {
        params: ["identifier"], args: [], returns: "Value" };
    POSE_LISTENER_DESTROY = Delete "pose_listener" / "destroy" {
        params: ["identifier"], args: [], returns: "Value" };
}

/// 表から行を探す。`profile_full` は `profile` として探す
#[allow(dead_code)]
pub(crate) fn find(op: CrudOp, class: &str, function: &str) -> Option<&'static ApiSpec> {
    let function = if function == LEGACY_PROFILE_FUNCTION {
        "profile"
    } else {
        function
    };
    ALL.iter()
        .find(|a| a.op == op && a.class == class && a.function == function)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn rows_are_unique() {
        let mut seen = BTreeSet::new();
        for a in ALL {
            assert!(
                seen.insert((a.op, a.class, a.function)),
                "{:?} {} が表に 2 回ある",
                a.op,
                a.path()
            );
        }
    }

    #[test]
    fn same_path_is_one_kind() {
        // class/function が同じなら CRUD の種類も 1 つ (HTTP のパスで区別できるように)
        let mut kinds = std::collections::BTreeMap::new();
        for a in ALL {
            if let Some(prev) = kinds.insert((a.class, a.function), a.op) {
                assert_eq!(prev, a.op, "{} の種類が 2 つある", a.path());
            }
        }
    }

    #[test]
    fn find_treats_profile_full_as_profile() {
        assert_eq!(
            find(CrudOp::Read, "process", "profile_full"),
            Some(&PROCESS_PROFILE)
        );
        assert_eq!(find(CrudOp::Update, "process", "profile"), None);
    }
}
