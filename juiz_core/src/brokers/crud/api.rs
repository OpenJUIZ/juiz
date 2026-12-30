//! CRUD ブローカーの API の対応表 (issue #746)。
//!
//! 1 つの API を「クラス名・関数名・CRUD の種類・パラメータ・引数・戻り値の型」で 1 行に書く。
//! クライアント側 (`CRUDBrokerProxyAdapter`) は要求を送るときに、サーバー側
//! (`crud_callback_container`) は受け口を登録するときに、この表の定数を使う。
//! クラス名・関数名・種類の文字列を書くのはこの表だけにする。
//!
//! - **パラメータ** (`params`): `HashMap<String, String>` で送る値 (HTTP ならクエリ)。
//!   ブローカーが足す [`COMMON_PARAMS`] は書かない。
//! - **引数** (`args`): 本体で送る値 (create は `Value`、update は `CapsuleMap`)。
//!   `*` は「呼び出しの引数をそのまま全部」の意味 (process/call など)。
//! - **戻り値**: 応答のカプセルの中身の型と説明。説明のためだけの文字列。
//!
//! HTTP の OpenAPI 定義 (`/api-docs/openapi.json`) もこの表から作る (issue #747、
//! `brokers/http/http_router/openapi.rs`)。行の `///` は操作の説明、`returns` は 200 の説明、
//! `body` は本体の説明、`"名前" = "説明"` はパラメータの説明になる。
//!
//! 新しい API を足すときは、ここに 1 行足してから、クライアントとサーバーの両方で定数を使う。
//! 表とサーバーの受け口が 1 対 1 であることは、crud_callback_container のテストで確かめる。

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
    /// パラメータの説明 (名前, 説明)。説明のあるものだけ。HTTP の OpenAPI 定義に出す
    pub param_docs: &'static [(&'static str, &'static str)],
    /// 本体の引数の名前。`*` は呼び出しの引数をそのまま全部
    pub args: &'static [&'static str],
    /// 本体の説明。無ければ [`ApiSpec::args`] から作る (HTTP の OpenAPI 定義に出す)
    pub body: Option<&'static str>,
    /// 応答の中身の型と説明。HTTP の OpenAPI 定義では 200 の説明になる
    pub returns: &'static str,
    /// 行の説明 (`///` のコメント)。HTTP の OpenAPI 定義では操作の説明になる
    pub doc: &'static str,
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

    /// パラメータの説明
    pub(crate) fn param_doc(&self, name: &str) -> Option<&'static str> {
        self.param_docs
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, d)| *d)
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

/// 表の 1 行の書き方 (`///` は API の説明として外に出る。実装のための覚え書きは `//` で書く):
///
/// ```text
/// /// 行の説明
/// NAME = Read "class" / "function" {
///     params: ["identifier", "since" = "パラメータの説明"],
///     args: ["arg_name"],
///     body: "本体の説明",          // 省略できる
///     returns: "戻り値の型と説明" };
/// ```
macro_rules! crud_api {
    ($(
        $(#[doc = $doc:literal])*
        $name:ident = $op:ident $class:literal / $function:literal {
            params: [$($param:literal $(= $param_doc:literal)?),* $(,)?],
            args: [$($arg:literal),* $(,)?],
            $(body: $body:literal,)?
            returns: $returns:literal $(,)?
        };
    )*) => {
        $(
            $(#[doc = $doc])*
            pub(crate) const $name: ApiSpec = ApiSpec {
                op: CrudOp::$op,
                class: $class,
                function: $function,
                params: &[$($param),*],
                param_docs: &[$($(($param, $param_doc),)?)*],
                args: &[$($arg),*],
                body: crud_api!(@opt $($body)?),
                returns: $returns,
                doc: concat!($($doc, "\n"),*),
            };
        )*
        /// 表のすべての行
        #[allow(dead_code)]
        pub(crate) const ALL: &[ApiSpec] = &[$($name),*];
    };
    (@opt) => { None };
    (@opt $v:literal) => { Some($v) };
}

crud_api! {
    // ---- system ----
    SYSTEM_PROFILE = Read "system" / "profile" {
        params: ["recursive"], args: [],
        returns: "System の profile。recursive=true ならつながった System (サブシステムとマスターシステム) の中身と各 System の接続 (connections) も入れる" };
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
        params: [], args: ["uuid"],
        body: "{\"uuid\": 外すサブシステムの UUID}",
        returns: "外したサブシステムの uuid と broker_proxy" };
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
    // その System が Process を受け持つか (識別子の broker が自分を指すか)
    PROCESS_IS_IN_CHARGE = Read "process" / "is_in_charge" {
        params: ["identifier"], args: [], returns: "bool" };
    PROCESS_LIST = Read "process" / "list" {
        params: ["recursive", "namespace"], args: [], returns: "Vec<ProcessIdentifier>" };
    PROCESS_OPENAPI_SPEC = Read "process" / "openapi_spec" {
        params: ["identifier"], args: [], returns: "Value" };
    PROCESS_CALL = Update "process" / "call" {
        params: ["identifier"], args: ["*"], returns: "CapsulePtr (出力)" };
    /// 一部の引数だけで呼び出す。省いた引数は p_apply・push 済みの値、それも無ければ既定値で補う (issue #83)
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
    /// 別の System の下流が pull する前に、出力が新しくなるかを尋ねる。ContainerProcess の ID も受ける
    PROCESS_IS_UPDATED = Read "process" / "is_updated" {
        params: ["identifier"], args: [], returns: "bool" };
    /// 別の System の下流が pull する。Process を invoke するが、出力側の接続には送らない。ContainerProcess の ID も受ける
    PROCESS_PULL = Update "process" / "pull" {
        params: ["identifier"], args: [],
        returns: "CapsulePtr (出力)。値なしなら {\"juiz.none\": true}" };
    PROCESS_DESTROY = Delete "process" / "destroy" {
        params: ["identifier"], args: [], returns: "ProcessProfile" };

    // ---- container ----
    /// 引数は `__manifest__` と、Container の生成関数に渡す残り
    CONTAINER_CREATE = Create "container" / "create" {
        params: [], args: ["__manifest__", "*"], returns: "ContainerProfile" };
    CONTAINER_PROFILE = Read "container" / "profile" {
        params: ["identifier"], args: [], returns: "ContainerProfile" };
    // HTTP の OpenAPI 定義は http_router/container.rs (404 の意味を書く)
    CONTAINER_MODEL_INFO = Read "container" / "model_info" {
        params: ["identifier"], args: [],
        returns: "モデル情報 (juiz_std.model.ContainerModelInfo)。モデルが無ければ null" };
    // HTTP の OpenAPI 定義は http_router/container.rs (HTTP では生のバイト列、ETag・304)
    CONTAINER_MODEL = Read "container" / "model" {
        params: ["identifier"], args: [], returns: "Value" };
    CONTAINER_LIST = Read "container" / "list" {
        params: ["recursive", "namespace"], args: [], returns: "Vec<ContainerIdentifier>" };
    // HTTP の OpenAPI 定義は http_router/container.rs (400 の意味を書く)
    CONTAINER_SET_MODEL = Update "container" / "set_model" {
        params: ["identifier"], args: ["model"],
        returns: "差し替えた後のモデル情報 (juiz_std.model.ContainerModelInfo)。外したら null" };
    CONTAINER_DESTROY = Delete "container" / "destroy" {
        params: ["identifier"], args: [], returns: "ContainerProfile" };
    /// Transformations (issue #370)。reference などは引数でもよい
    CONTAINER_POSE = Read "container" / "pose" {
        params: [
            "identifier" = "Container の ID か名前 (根のネームスペースから解決する)",
            "reference" = "基準 Container の ID か名前",
            "reference_system" = "基準を、この UUID の System から取り込んだ写しだけから探す (別 System から回されたとき、§19.8)",
        ],
        args: [], returns: "基準から見た ContainerPose (juiz_std.geometry.PoseStamped)" };
    CONTAINER_POSE_STATE = Read "container" / "pose_state" {
        params: [
            "identifier" = "Container の ID か名前",
            "since" = "前回受け取った version。同じなら entries を省く",
            "system" = "前回受け取った system (相手の UUID)。今の UUID と違えば since を無視する",
            "subscriber" = "取りに来た System の UUID (container/profile の remote_children に出る)",
            "destination" = "取りに来た System での終点の ID (複数なら `,` 区切り)",
            "timeout" = "取りに来た側の timeout [秒] (remote_children から消すまでの時間、既定 3.0)",
        ],
        args: [],
        returns: "{identifier, system, version, changed, entries: [{anchor, origin_system, origin_anchor, pose, stamp, version}]} (System をまたぐ Transform の取り込みに使う、§19.4)" };
    CONTAINER_SET_POSE = Update "container" / "set_pose" {
        params: [
            "identifier" = "Container の ID か名前",
            "reference",
            "reference_system" = "基準を、この UUID の System から取り込んだ写しだけから探す (§19.8)",
        ],
        args: ["reference", "pose"],
        body: "{\"reference\": <基準 Container>, \"pose\": <juiz_std.geometry.Pose>}",
        returns: "書いた後の ContainerPose (juiz_std.geometry.PoseStamped)" };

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
    /// 一部の引数だけで呼び出す。省いた引数は p_apply・push 済みの値、それも無ければ既定値で補う (issue #83)
    CONTAINER_PROCESS_CALL_PARTIAL = Update "container_process" / "call_partial" {
        params: ["identifier"], args: ["*"], returns: "CapsulePtr (出力)" };
    CONTAINER_PROCESS_EXECUTE = Update "container_process" / "execute" {
        params: ["identifier"], args: [], returns: "CapsulePtr (出力)" };
    CONTAINER_PROCESS_P_APPLY = Update "container_process" / "p_apply" {
        params: ["identifier"], args: ["arg_name", "value"], returns: "CapsulePtr" };
    CONTAINER_PROCESS_DESTROY = Delete "container_process" / "destroy" {
        params: ["identifier"], args: [], returns: "ProcessProfile" };

    // ---- any_process (Process と ContainerProcess をまとめたもの、issue #112) ----
    // サーバーだけ (HTTP の /api/any_process から)
    ANY_PROCESS_PROFILE = Read "any_process" / "profile" {
        params: ["identifier"], args: [], returns: "ProcessProfile" };
    // サーバーだけ (HTTP の /api/any_process から)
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
    // 共有メモリ (IPC) の push も同じ行 (`CRUDBrokerProxy::topic_push_shared`)
    TOPIC_PUSH = Update "topic" / "push" {
        params: ["topic_name", "system_uuid"], args: ["input"], returns: "() (空のカプセル)" };
    TOPIC_REQUEST_SUBSCRIBE = Update "topic" / "request_subscribe" {
        params: ["topic_name", "system_uuid"], args: [], returns: "Value" };
    TOPIC_REQUEST_PUBLISH = Update "topic" / "request_publish" {
        params: ["topic_name", "system_uuid"], args: [], returns: "Value" };

    // ---- connection ----
    // HTTP の OpenAPI 定義の本体の型は http_router/connection.rs が足す
    CONNECTION_CREATE = Create "connection" / "create" {
        params: [], args: ["__manifest__"], returns: "ConnectionProfile" };
    CONNECTION_PROFILE = Read "connection" / "profile" {
        params: ["identifier"], args: [], returns: "ConnectionProfile" };
    CONNECTION_LIST = Read "connection" / "list" {
        params: ["recursive"], args: [], returns: "Vec<String>" };
    CONNECTION_DESTROY = Delete "connection" / "destroy" {
        params: [
            "identifier",
            "requester_system" = "別 System から回されたとき、その System の UUID。受けた System が持つ側だけを外す",
        ], args: [], returns: "ConnectionProfile" };

    // ---- composite (issue #171) ----
    COMPOSITE_CREATE = Create "composite" / "create" {
        params: [], args: ["__manifest__"],
        body: "{\"__manifest__\": <Composite の定義 (conf の composites: の 1 件と同じ形)>}",
        returns: "Factory の manifest (ProcessManifest)" };
    COMPOSITE_LIST = Read "composite" / "list" {
        params: [], args: [], returns: "Composite の型名の配列" };
    /// identifier は型名
    COMPOSITE_PROFILE = Read "composite" / "profile" {
        params: ["identifier"], args: [], returns: "Factory の manifest (ProcessManifest)" };
    COMPOSITE_DESTROY = Delete "composite" / "destroy" {
        params: ["identifier"], args: [], returns: "消した Factory の manifest (ProcessManifest)" };
    COMPOSITE_CONTAINER_CREATE = Create "composite_container" / "create" {
        params: [], args: ["__manifest__"],
        body: "{\"__manifest__\": <conf の composite_containers: の 1 件と同じ形>}",
        returns: "CompositeContainer の profile (ContainerProfile)" };

    // ---- type (issue #193) ----
    TYPE_LIST = Read "type" / "list" {
        params: [], args: [],
        returns: "登録している名前付き型の配列 ({identifier, name, fingerprint, short_identifier, kind, used_by})" };
    TYPE_SCHEMA = Read "type" / "schema" {
        params: ["identifier"], args: [],
        returns: "型参照 {name, fingerprint, avro}。identifier は <完全名>@sha256:… か完全名だけ" };

    // ---- naming (docs/spec/naming.md §9.4、issue #618) ----
    // サーバーだけ (HTTP の /api/naming から)
    NAMING_LIST = Read "naming" / "list" {
        params: [
            "check" = "true なら各登録に system/profile を問い合わせ、応答しないものに alive: false を付ける",
            "lan" = "true なら LAN (mDNS、feature naming-mdns の juiz のとき) で見つけた登録 (found: \"lan\") と、\nconf の option.naming.peers に聞いた登録 (found: \"peer\") も足す。machine は相手の機械名",
            "connected" = "true なら、この System が別の機械に http でつないでいる System の登録も足す (found: \"connected\")。peers が使う",
        ],
        args: [],
        returns: "この System がいる機械の登録の配列 ({format, name, namespace, uuid, pid, host, juiz_version, started_at, package, brokers, alive, machine})。juiz name list --json と同じ形" };
    // サーバーだけ (HTTP の /api/naming から)
    NAMING_RESOLVE = Read "naming" / "resolve" {
        params: [
            "name" = "登録名 (mobile_sim、robot1/mobile_sim、/mobile_sim、mobile_sim@robot1-pc)",
            "lan" = "true ならこの機械と LAN・peers の両方を見る。既定はこの機械で見つからなかったときだけ LAN・peers を見る",
        ],
        args: [],
        returns: "名前に当てはまる、生きている候補の配列 (naming/list の要素と同じ形)。1 つに選ばない" };

    // ---- Transformations (issue #370) ----
    /// 値はパラメータでも `__manifest__` でもよい。終点が別 System なら、その System で作る
    TRANSFORM_CREATE = Create "transform" / "create" {
        params: ["source", "destination", "translation", "rotation", "rate", "timeout", "source_system"],
        args: ["__manifest__"],
        body: "{\"source\": <始点>, \"destination\": <終点>, \"translation\": <juiz_std.geometry.Vector3>, \"rotation\": <juiz_std.geometry.Quaternion>, \"rate\": <Hz>, \"timeout\": <秒>}。translation・rotation・rate・timeout は省略可。終点が別 System なら、その System で作る",
        returns: "Transform の profile" };
    TRANSFORM_LIST = Read "transform" / "list" {
        params: [], args: [], returns: "Transform の ID (transform://<始点>|<終点>) の配列" };
    TRANSFORM_PROFILE = Read "transform" / "profile" {
        params: [
            "identifier" = "Transform の ID (transform://<始点>|<終点>)",
            "source_system" = "別 System から回されたとき、始点の System の UUID (§19.2 の 7)",
        ],
        args: [], returns: "{identifier, source, destination, transform, stamp, remote?}" };
    TRANSFORM_UPDATE = Update "transform" / "update" {
        params: [
            "identifier" = "Transform の ID (transform://<始点>|<終点>)",
            "source_system" = "別 System から回されたとき、始点の System の UUID (§19.2 の 7)",
        ],
        args: ["translation", "rotation"],
        body: "{\"translation\": <Vector3>, \"rotation\": <Quaternion>}。省いたものは今のまま",
        returns: "Transform の profile" };
    TRANSFORM_DESTROY = Delete "transform" / "destroy" {
        params: [
            "identifier" = "Transform の ID (transform://<始点>|<終点>)",
            "source_system" = "別 System から回されたとき、始点の System の UUID (§19.2 の 7)",
        ],
        args: [], returns: "消した Transform の profile" };
    ANCHOR_LIST = Read "anchor" / "list" {
        params: [], args: [], returns: "Anchor の ID の配列" };
    ANCHOR_UPDATE = Update "anchor" / "update" {
        params: ["identifier"], args: [], returns: "{identifier, stamp}" };
    /// `anchor` が無ければ `identifier`
    TRANSFORMATIONS_TREE = Read "transformations" / "tree" {
        params: ["anchor" = "Anchor の ID か名前", "identifier"], args: [],
        returns: "{identifier, pose, transform?, children: [...]} の入れ子" };
    /// 値はパラメータでも `__manifest__` でもよい
    POSE_LISTENER_CREATE = Create "pose_listener" / "create" {
        params: ["container", "process", "arg", "reference", "on_update", "initial"],
        args: ["__manifest__"],
        body: "{\"container\", \"process\", \"arg\"?, \"reference\"?, \"on_update\"?, \"initial\"?}",
        returns: "Pose 通知の profile" };
    POSE_LISTENER_LIST = Read "pose_listener" / "list" {
        params: [], args: [], returns: "Pose 通知の ID の配列" };
    POSE_LISTENER_PROFILE = Read "pose_listener" / "profile" {
        params: ["identifier"], args: [],
        returns: "{identifier, container, process, arg, reference, on_update, initial}" };
    POSE_LISTENER_DESTROY = Delete "pose_listener" / "destroy" {
        params: ["identifier"], args: [], returns: "外した Pose 通知の profile" };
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
