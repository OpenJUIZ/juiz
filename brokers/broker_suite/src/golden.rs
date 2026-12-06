//! ワイヤ形式のゴールデンテスト (リファクタリング Step 0、issue #743)
//!
//! BrokerProxy の API を決まった順に呼び ([`scenario`])、CRUD の層 ([`CRUDBrokerProxy`] の
//! create・read・update・delete) を通る要求と応答をすべて記録して、ブローカーごとの golden
//! (`golden/wire_format/<ブローカー>.json`) と比べる。いまは HTTP (`http.json`、juiz_core の
//! `brokers::wire_format`) と C ABI (`tcptest.json`、juiz_tcp_test_broker の `wire_format`)。
//!
//! - 記録するのは `{op, class, function, param, payload, response | error}`。
//!   要求の形 (class・function・param・payload) は CRUDBrokerProxyHolder が作り、応答はサーバー側の
//!   crud_callback_container が返す。どちらもリファクタリングで動かすので、ここで固定する。
//! - ブローカーをまたいだ一致は、このモジュールの単体テスト (`goldens_agree_across_brokers`) が
//!   golden どうしを比べて確かめる。エラーの文面はブローカーごとに包み方が違う (HTTP は状態コードと本文) ので、
//!   そこだけは比べない (エラーになったことは比べる)。
//! - 実行ごとに変わる値はならしてから比べる ([`Normalizer`])。UUID は `<uuid:N>` (出てきた順の番号)、
//!   ブローカーの型名と住所は `<broker>`・`<addr>`、
//!   例のプラグインの置き場所は `<target>` (共有ライブラリのパスは OS で違うので `<plugin:名前>`)、時刻 (`{sec, nanosec}`) は `<time>`、`port` の数は `<port>`。
//!   System の profile の `broker_factories` は、テストのバイナリが何を登録したか (feature など) で変わるので、
//!   試しているブローカーの分だけを残す。
//! - 配列は、ならした後の文字列の順に並べ替えてから比べる。一覧 (`process/list` など) の順は HashMap の順で
//!   決まらないため。並び順そのものは golden では確かめない。
//! - 作り直すとき: `JUIZ_UPDATE_GOLDEN=1` を付けてテストを走らせると golden を書き直す。
//!   形が変わったときは、PR で golden の差分を見せて理由を書く (CONTRIBUTING.md の「テスト」)。
//!   途中で止まるときは `JUIZ_GOLDEN_TRACE=1` で記録をその場で出せる。
//!
//! 含めていない API: `system/add_subsystem`・`system/add_mastersystem` の正しい要求 (別の System が要る。
//! 壊れた profile のエラー応答は含める、issue #745)、`topic/push` の共有メモリ (IPC だけ)。

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use juiz_core::prelude::*;
use juiz_core::transformations::api_types::PoseStateQuery;
use juiz_core::{CRUDBrokerProxy, CRUDBrokerProxyHolder};
use juiz_sdk::connection_identifier::ConnectionIdentifier;
use juiz_sdk::geometry::{Pose, Quaternion, Vector3};
use juiz_sdk::manifests::{CompositeManifest, PoseListenerManifest, TransformManifest};
use juiz_sdk::types::{DataType, RecordField, RecordType, TypeSchema};

use crate::fixture::target_dir;
use crate::support::{args, find_process, wait_until};

/// golden を書き直す環境変数
pub const UPDATE_ENV: &str = "JUIZ_UPDATE_GOLDEN";

/// 記録をその場で標準エラーに出す環境変数 (途中で止まったときの調べもの用)
pub const TRACE_ENV: &str = "JUIZ_GOLDEN_TRACE";

/// golden の置き場所。label はブローカーの名前 (http・tcptest)
pub fn golden_path(label: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("golden/wire_format/{label}.json"))
}

// ---- 記録 ----

/// 記録を止めているか (EC の状態を待つ間など、回数が実行ごとに変わる呼び出しを記録しない)
#[derive(Clone, Default)]
pub struct Log {
    records: Arc<Mutex<Vec<Value>>>,
    paused: Arc<Mutex<bool>>,
}

impl Log {
    fn push(&self, v: Value) {
        if !*self.paused.lock().unwrap() {
            if std::env::var_os(TRACE_ENV).is_some() {
                eprintln!("golden: {v}");
            }
            self.records.lock().unwrap().push(v);
        }
    }

    /// f の間は記録しない
    pub fn quiet<T>(&self, f: impl FnOnce() -> T) -> T {
        *self.paused.lock().unwrap() = true;
        let r = f();
        *self.paused.lock().unwrap() = false;
        r
    }

    pub fn records(&self) -> Vec<Value> {
        self.records.lock().unwrap().clone()
    }
}

/// 別の CRUDBrokerProxy を包み、通った要求と応答を [`Log`] に残す
pub struct Recorder {
    inner: Box<dyn CRUDBrokerProxy>,
    log: Log,
}

impl Recorder {
    pub fn new(inner: Box<dyn CRUDBrokerProxy>, log: Log) -> Recorder {
        Recorder { inner, log }
    }

    fn record(
        &self,
        op: &str,
        class_name: &str,
        function_name: &str,
        param: &HashMap<String, String>,
        payload: Option<Value>,
        result: &JuizResult<CapsulePtr>,
    ) {
        let mut v = jvalue!({
            "op": op,
            "class": class_name,
            "function": function_name,
            "param": param,
        });
        if let Some(p) = payload {
            v["payload"] = p;
        }
        match result {
            Ok(c) => v["response"] = capsule_json(c),
            Err(e) => v["error"] = jvalue!(format!("{e:#}")),
        }
        self.log.push(v);
    }
}

/// カプセルを記録用の JSON にする。値なら値 (option があれば `__option__` を足す)、それ以外は種類だけ
pub fn capsule_json(c: &CapsulePtr) -> Value {
    if c.is_none_marked() {
        return jvalue!({"__capsule__": "none"});
    }
    if c.is_empty().unwrap_or(false) {
        return jvalue!({"__capsule__": "empty"});
    }
    if c.is_value().unwrap_or(false) {
        let value = c.lock_as_value(|v| v.clone()).unwrap_or(Value::Null);
        let options = c
            .lock_as_capsule(|c| c.get_options().clone())
            .unwrap_or_default();
        if options.is_empty() {
            return value;
        }
        return jvalue!({"__capsule__": "value", "value": value, "__option__": options});
    }
    if c.is_image().unwrap_or(false) {
        return c
            .lock_as_image(
                |i| jvalue!({"__capsule__": "image", "width": i.width(), "height": i.height()}),
            )
            .unwrap_or(Value::Null);
    }
    jvalue!({"__capsule__": "other"})
}

fn capsule_map_json(m: &CapsuleMap) -> Value {
    let mut map = serde_json::Map::new();
    for (k, v) in m.get_map().iter() {
        map.insert(k.clone(), capsule_json(v));
    }
    let mut v = jvalue!({ "args": Value::Object(map) });
    if !m.get_params().is_empty() {
        v["params"] = jvalue!(m.get_params());
    }
    v
}

impl CRUDBrokerProxy for Recorder {
    fn create(
        &self,
        class_name: &str,
        function_name: &str,
        payload: Value,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        let p = payload.clone();
        let r = self
            .inner
            .create(class_name, function_name, payload, param.clone());
        self.record("create", class_name, function_name, &param, Some(p), &r);
        r
    }

    fn delete(
        &self,
        class_name: &str,
        function_name: &str,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        let r = self.inner.delete(class_name, function_name, param.clone());
        self.record("delete", class_name, function_name, &param, None, &r);
        r
    }

    fn read(
        &self,
        class_name: &str,
        function_name: &str,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        let r = self.inner.read(class_name, function_name, param.clone());
        self.record("read", class_name, function_name, &param, None, &r);
        r
    }

    fn update(
        &self,
        class_name: &str,
        function_name: &str,
        payload: CapsuleMap,
        param: HashMap<String, String>,
    ) -> JuizResult<CapsulePtr> {
        let p = capsule_map_json(&payload);
        let r = self
            .inner
            .update(class_name, function_name, payload, param.clone());
        self.record("update", class_name, function_name, &param, Some(p), &r);
        r
    }
}

// ---- ならし ----

/// 実行ごとに変わる値を決まった文字列に置き換える
pub struct Normalizer {
    /// 置き換える文字列 (長いものから順に当てる)
    replace: Vec<(String, String)>,
    /// 応答の中の、ブローカーの型名そのものの文字列
    broker_type_name: String,
    uuids: HashMap<String, usize>,
}

impl Normalizer {
    pub fn new(broker_type_name: &str, port: i64) -> Normalizer {
        let target = target_dir();
        let target = std::fs::canonicalize(&target).unwrap_or(target);
        let mut replace = vec![
            (format!("{broker_type_name}://"), "<broker>://".to_owned()),
            (format!("::{broker_type_name}"), "::<broker>".to_owned()),
            (
                format!("/broker_factory/{broker_type_name}::"),
                "/broker_factory/<broker>::".to_owned(),
            ),
            (format!("127.0.0.1:{port}"), "<addr>".to_owned()),
            (format!("localhost:{port}"), "<addr>".to_owned()),
            (target.to_string_lossy().into_owned(), "<target>".to_owned()),
            (plugin_dir_raw(), "<target>".to_owned()),
            (golden_fs_dir_raw(), "<fs_dir>".to_owned()),
        ];
        replace.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        Normalizer {
            replace,
            broker_type_name: broker_type_name.to_owned(),
            uuids: HashMap::new(),
        }
    }

    pub fn value(&mut self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.string(s)),
            Value::Array(a) => {
                let mut items: Vec<Value> = a.iter().map(|x| self.value(x)).collect();
                items.sort_by_key(|x| x.to_string());
                Value::Array(items)
            }
            Value::Object(m) => {
                // 時刻 ({sec, nanosec}) は値を見ない
                let is_time = m.contains_key("sec") && m.contains_key("nanosec");
                let mut out = serde_json::Map::new();
                for (k, x) in m.iter() {
                    let k = self.string(k);
                    let x = if k == "broker_factories" {
                        self.own_broker_factory(x)
                    } else if k == "port" && x.is_i64() {
                        jvalue!("<port>")
                    } else if is_time && (k == "sec" || k == "nanosec") {
                        jvalue!("<time>")
                    } else {
                        self.value(x)
                    };
                    out.insert(k, x);
                }
                Value::Object(out)
            }
            _ => v.clone(),
        }
    }

    /// `broker_factories` のうち、試しているブローカーの分だけを残す
    /// (core_store では型名をキーにした object、system_store では型名の配列)
    fn own_broker_factory(&mut self, v: &Value) -> Value {
        let own = self.broker_type_name.clone();
        match v {
            Value::Object(m) => {
                let mut out = serde_json::Map::new();
                if let Some(x) = m.get(&own) {
                    out.insert("<broker>".to_owned(), self.value(x));
                }
                Value::Object(out)
            }
            Value::Array(a) => Value::Array(
                a.iter()
                    .filter(|x| x.as_str() == Some(own.as_str()))
                    .map(|x| self.value(x))
                    .collect(),
            ),
            _ => self.value(v),
        }
    }

    fn string(&mut self, s: &str) -> String {
        if s == self.broker_type_name {
            return "<broker>".to_owned();
        }
        if let Some(stem) = plugin_stem(s) {
            return format!("<plugin:{stem}>");
        }
        let mut s = s.to_owned();
        for (from, to) in self.replace.iter() {
            if !from.is_empty() {
                s = s.replace(from.as_str(), to);
            }
        }
        self.replace_uuids(&s)
    }

    /// `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` を `<uuid:N>` にする。N は出てきた順
    fn replace_uuids(&mut self, s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = String::new();
        let mut i = 0;
        while i < bytes.len() {
            if i + 36 <= bytes.len() && is_uuid(&bytes[i..i + 36]) {
                let u = s[i..i + 36].to_ascii_lowercase();
                let n = self.uuids.len();
                let n = *self.uuids.entry(u).or_insert(n);
                out.push_str(&format!("<uuid:{n}>"));
                i += 36;
            } else {
                let ch = s[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        out
    }
}

/// 共有ライブラリのパス (`.../libfoo.so`・`.../libfoo.dylib`・`...\\foo.dll`) なら `foo`。
/// OS で置き場所と名前の付け方が違うので、golden には名前だけを残す
fn plugin_stem(s: &str) -> Option<String> {
    let suffix = std::env::consts::DLL_SUFFIX;
    if !s.ends_with(suffix) || s.contains(' ') {
        return None;
    }
    let file = s.rsplit(['/', '\\']).next()?;
    let file = file.strip_suffix(suffix)?;
    let file = file
        .strip_prefix(std::env::consts::DLL_PREFIX)
        .unwrap_or(file);
    Some(file.to_owned())
}

fn plugin_dir_raw() -> String {
    target_dir().to_string_lossy().into_owned()
}

/// `system/filesystem_list` で一覧する空のディレクトリ (issue #757)。
/// 中身と書き方が OS や機械で変わらないように、絶対パスの空のディレクトリを使い、パスは `<fs_dir>` にならす
fn golden_fs_dir() -> PathBuf {
    target_dir().join("golden_fs_dir")
}

fn golden_fs_dir_raw() -> String {
    golden_fs_dir().to_string_lossy().into_owned()
}

fn is_uuid(b: &[u8]) -> bool {
    b.iter().enumerate().all(|(i, c)| match i {
        8 | 13 | 18 | 23 => *c == b'-',
        _ => c.is_ascii_hexdigit(),
    })
}

/// キーの順を決めて、比べやすい形で書く
fn canonical(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let sorted: BTreeMap<&String, Value> =
                m.iter().map(|(k, x)| (k, canonical(x))).collect();
            let mut out = serde_json::Map::new();
            for (k, x) in sorted {
                out.insert(k.clone(), x);
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(canonical).collect()),
        _ => v.clone(),
    }
}

/// records を golden と比べる。[`UPDATE_ENV`] があれば golden を書き直す。
/// 違えば、実際の記録を `target/golden-actual/<label>.json` に書き、最初に違う記録を出して失敗する
pub fn compare_with_golden(label: &str, records: &[Value]) -> JuizResult<()> {
    let path = golden_path(label);
    let actual = canonical(&Value::Array(records.to_vec()));
    let text = serde_json::to_string_pretty(&actual)? + "\n";
    if std::env::var_os(UPDATE_ENV).is_some_and(|v| !v.is_empty()) {
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, &text)?;
        eprintln!("golden updated: {path:?} ({} records)", records.len());
        return Ok(());
    }
    let expected_text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!("can not read {path:?}: {e}. Run with {UPDATE_ENV}=1 to create it.")
    });
    let expected: Value = serde_json::from_str(&expected_text)?;
    if expected == actual {
        return Ok(());
    }
    let out_dir = target_dir().join("../golden-actual");
    let _ = std::fs::create_dir_all(&out_dir);
    let out = out_dir.join(format!("{label}.json"));
    let _ = std::fs::write(&out, &text);
    let e = expected.as_array().cloned().unwrap_or_default();
    let a = actual.as_array().cloned().unwrap_or_default();
    let i = e
        .iter()
        .zip(a.iter())
        .position(|(x, y)| x != y)
        .unwrap_or(e.len().min(a.len()));
    let show = |v: Option<&Value>| {
        v.map(|v| serde_json::to_string_pretty(v).unwrap())
            .unwrap_or_else(|| "(none)".to_owned())
    };
    let at = match (e.get(i), a.get(i)) {
        (Some(x), Some(y)) => first_difference(x, y, String::new()).unwrap_or_default(),
        _ => String::new(),
    };
    panic!(
        "wire format differs from {path:?} ({label}).\n\
         records: expected {}, actual {}. first difference at #{i} {at}\n\
         --- expected\n{}\n--- actual\n{}\n\
         The whole actual records are written to {out:?}.\n\
         If the change is intended, run with {UPDATE_ENV}=1 and show the diff of the golden in the PR.",
        e.len(),
        a.len(),
        show(e.get(i)),
        show(a.get(i)),
    );
}

// ---- 相手の System ----

struct Part {}

fn record_pose(args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(args.get("pose")?.lock_as_value(|v| v.clone())?.into())
}

fn twist() -> TypeSchema {
    TypeSchema::from_data_type(&DataType::Record(
        RecordType::new("golden.geometry", "Twist")
            .field(RecordField::new("linear", DataType::Double))
            .field(RecordField::new("angular", DataType::Double)),
    ))
    .unwrap()
}

fn make_twist(_: CapsuleMap) -> JuizResult<Capsule> {
    Ok(jvalue!({"linear": 1.0, "angular": 0.0}).into())
}

/// [`crate::fixture::rust_system_manifest`] の System に、Transformations と型の確認に使う
/// Container (`part` の base0・camera0)・Process (`record` の rec0、`make_twist`) を足す
fn prepare(system: &mut System) -> JuizResult<()> {
    let mut cb = system.core_broker().lock_mut()?;
    let w = cb.worker_mut();
    let juiz_sdk::factory::ContainerFactoryStruct(m, constructor) =
        juiz_sdk::factory::container_factory(ContainerManifest::new("part"), |_| {
            Ok(Box::new(Part {}))
        });
    w.store_mut()
        .containers
        .register_factory("part", container_factory_create(m, constructor)?)?;
    for n in ["base0", "camera0"] {
        w.create_container_ref("part", n, Vec::<(&str, Value)>::new().into())?;
    }
    let pm = ProcessManifest::new("record").add_object_arg("pose", "", jvalue!({}));
    w.store_mut()
        .processes
        .register_factory("record", process_factory_create(pm, record_pose)?)?;
    w.create_process_ref(&ProcessManifest::new("record").name("rec0"))?;
    let pf = process_factory_create(
        ProcessManifest::new("make_twist").set_output_schema(Some(twist()))?,
        make_twist,
    )?;
    w.store_mut().processes.register_factory("make_twist", pf)?;
    Ok(())
}

/// ゴールデンテストの本体。`manifest` の System を起動し、`new_proxy` で作った CRUDBrokerProxy を
/// [`Recorder`] で包んで [`scenario`] を走らせ、golden と比べる。
///
/// * `broker_type_name` - 識別子の broker_type_name (http・tcptest など)
/// * `port` - サーバーのポート (住所をならすのに使う)
/// * `broker_name` - BrokerProxy の名前 (`localhost:<port>` など)
pub fn check_wire_format(
    label: &str,
    manifest: Value,
    broker_type_name: &str,
    port: i64,
    broker_name: &str,
    new_proxy: &dyn Fn() -> JuizResult<Box<dyn CRUDBrokerProxy>>,
) -> JuizResult<()> {
    System::new(manifest)?.setup()?.run_and_do_once(|system| {
        prepare(system)?;
        let log = Log::default();
        let holder = CRUDBrokerProxyHolder::new(
            "GoldenRecorder",
            broker_type_name,
            broker_name,
            Box::new(Recorder::new(new_proxy()?, log.clone())),
        )?;
        {
            let mut bp = juiz_write(&holder)?;
            scenario(&mut *bp, &log)?;
        }
        let mut n = Normalizer::new(broker_type_name, port);
        let records: Vec<Value> = log.records().iter().map(|r| n.value(r)).collect();
        compare_with_golden(label, &records)
    })
}

// ---- 呼ぶ順 ----

/// 失敗してよい呼び出し。結果は記録に残る
fn ignore<T>(_: JuizResult<T>) {}

fn composite(v: Value) -> CompositeManifest {
    serde_json::from_value(v).expect("invalid CompositeManifest in golden test")
}

/// BrokerProxy の API を決まった順に一通り呼ぶ。成否は golden で確かめるので、ここでは確かめない
/// (続きに要る値が取れないときだけ失敗する)
pub fn scenario(bp: &mut dyn BrokerProxy, log: &Log) -> JuizResult<()> {
    let fixed_uuid = uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000001")?;

    // System
    ignore(bp.system_profile());
    ignore(bp.system_profile_recursive_via(&[]));
    ignore(bp.system_profile_recursive_via(&[fixed_uuid]));
    ignore(bp.system_walk_via(&[]));
    ignore(bp.system_uuid());
    // 空のディレクトリを一覧する (issue #757)。応答は空の配列
    let fs_dir = golden_fs_dir();
    std::fs::create_dir_all(&fs_dir)?;
    ignore(bp.system_filesystem_list(fs_dir));
    ignore(bp.system_remove_subsystem(fixed_uuid));
    // 壊れた profile はエラー応答になり、サーバーは panic しない (issue #745)。
    // 別の System が要る正しい profile は含めない
    ignore(bp.system_add_subsystem(jvalue!(1)));
    ignore(bp.system_add_mastersystem(jvalue!(1)));
    ignore(bp.system_add_mastersystem(jvalue!({"subsystem": {"uuid": "x"}})));
    ignore(bp.system_add_mastersystem(
        jvalue!({"subsystem": {"broker_type": "nothing", "broker_name": "localhost"}}),
    ));
    let missing = "golden_missing_plugin".to_owned();
    ignore(bp.system_load_process("rust".to_owned(), missing.clone()));
    ignore(bp.system_load_container("rust".to_owned(), missing.clone()));
    ignore(bp.system_load_container_process("rust".to_owned(), missing.clone()));
    ignore(bp.system_load_component("rust".to_owned(), missing.clone()));

    // Broker
    let mut brokers = bp.broker_list(false)?;
    brokers.sort();
    ignore(bp.broker_list(true));
    for id in brokers.iter() {
        ignore(bp.broker_profile(id));
    }
    ignore(bp.broker_profile(&"core://core/broker/none::none".to_owned()));

    // Process
    let ids = bp.process_list(false, None)?;
    ignore(bp.process_list(true, None));
    let inc0 = find_process(&ids, "inc0").clone();
    let inc1 = find_process(&ids, "inc1").clone();
    ignore(bp.process_profile(&inc0));
    ignore(bp.process_call(&inc0, args("arg1", 10)));
    ignore(bp.process_push_by(&inc0, "arg1".to_owned(), jvalue!(7).into()));
    ignore(bp.process_p_apply(&inc0, "arg1", jvalue!(30).into()));
    ignore(bp.process_p_apply(&inc0, "no_such_arg", jvalue!(1).into()));
    ignore(bp.process_execute(&inc0));
    ignore(bp.process_call_partial(&inc0, CapsuleMap::new()));
    ignore(bp.process_call_partial(&inc0, args("arg1", 3)));
    ignore(bp.process_openapi_spec(&inc0));
    let mut unknown = inc0.clone();
    unknown.name = "nothing".to_owned();
    ignore(bp.process_profile(&unknown));
    ignore(bp.process_call(&unknown, args("arg1", 1)));
    let created = bp.process_create(&ProcessManifest::new("increment_process").name("inc_new"))?;
    ignore(bp.process_create(&ProcessManifest::new("no_such_type").name("x")));
    ignore(bp.process_destroy(&created.identifier()));
    ignore(bp.process_destroy(&created.identifier()));

    // Container・ContainerProcess
    let mut cids = bp.container_list(false, None)?;
    cids.sort_by_key(|id| id.to_string());
    ignore(bp.container_list(true, None));
    for id in cids.iter() {
        ignore(bp.container_profile(id));
    }
    let cps = bp.container_process_list(false, None)?;
    ignore(bp.container_process_list(true, None));
    let c0inc = find_process(&cps, "c0inc").clone();
    let c0get = find_process(&cps, "c0get").clone();
    ignore(bp.container_process_profile(&c0inc));
    ignore(bp.container_process_call(&c0get, CapsuleMap::new()));
    ignore(bp.container_process_call(&c0inc, args("arg1", 3)));
    ignore(bp.container_process_p_apply(&c0inc, "arg1", jvalue!(2).into()));
    ignore(bp.container_process_p_apply(&c0get, "arg1", jvalue!(2).into()));
    ignore(bp.container_process_execute(&c0inc));
    ignore(bp.container_process_call_partial(&c0inc, CapsuleMap::new()));
    ignore(bp.container_process_openapi_spec(&c0inc));
    ignore(bp.container_model_info("c0"));
    ignore(bp.container_model("c0"));
    ignore(bp.container_set_model("c0", &jvalue!({"path": "models/nothing.glb"})));
    let cprofile = bp.container_create(
        &ContainerManifest::new("example_container").name("c_new"),
        vec![("name", jvalue!("c_new")), ("initial_value", jvalue!(5))].into(),
    )?;
    let cid = cprofile.identifier();
    let pprofile = bp.container_process_create(
        &cid,
        &ProcessManifest::new("example_container_get").name("c_new_get"),
    )?;
    ignore(bp.container_process_create(&cid, &ProcessManifest::new("no_such_type").name("x")));
    ignore(bp.container_process_call(&pprofile.identifier(), CapsuleMap::new()));
    ignore(bp.container_process_destroy(&pprofile.identifier()));
    ignore(bp.container_process_destroy(&pprofile.identifier()));
    ignore(bp.container_destroy(&cid));
    ignore(bp.container_destroy(&cid));

    // EC
    let ec_ids: Vec<String> = bp
        .ec_list(false)?
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    ignore(bp.ec_list(true));
    let timer0 = ec_ids
        .iter()
        .find(|id| id.contains(crate::fixture::TIMER_EC))
        .expect("timer0 not listed")
        .clone();
    ignore(bp.ec_profile(&timer0));
    ignore(bp.ec_get_state(&timer0));
    ignore(bp.ec_start(&timer0));
    log.quiet(|| {
        wait_until(Duration::from_secs(5), || {
            Ok(bp.ec_get_state(&timer0)? == jvalue!("STARTED"))
        })
    })?;
    ignore(bp.ec_get_state(&timer0));
    ignore(bp.ec_stop(&timer0));
    log.quiet(|| {
        wait_until(Duration::from_secs(5), || {
            Ok(bp.ec_get_state(&timer0)? == jvalue!("STOPPED"))
        })
    })?;
    ignore(bp.ec_get_state(&timer0));
    let created =
        bp.ec_create(&jvalue!({"type_name": "TimerEC", "name": "timer1", "rate": 100.0}))?;
    ignore(bp.ec_create(&jvalue!({"type_name": "NoSuchEC", "name": "x"})));
    let timer1 = bp
        .ec_list(false)?
        .as_array()
        .and_then(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .find(|id| id.contains("timer1"))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| panic!("timer1 not listed: {created:?}"));
    ignore(bp.ec_destroy(&timer1));
    ignore(bp.ec_destroy(&timer1));
    ignore(bp.ec_get_state(&timer1));

    // Topic
    let topic = "golden_topic";
    ignore(bp.topic_list());
    ignore(bp.topic_request_subscribe(topic, Some(fixed_uuid)));
    ignore(bp.topic_request_publish(topic, Some(fixed_uuid)));
    ignore(bp.topic_request_subscribe(topic, None));
    ignore(bp.topic_request_subscribe_via(topic, Some(fixed_uuid), &[fixed_uuid]));
    ignore(bp.topic_request_publish_via(topic, None, &[fixed_uuid]));
    ignore(bp.topic_push(topic, jvalue!(1).into(), None));
    ignore(bp.topic_push(topic, jvalue!(1).into(), Some(fixed_uuid)));

    // Connection
    for ty in [
        ConnectionType::Pull,
        ConnectionType::Push,
        ConnectionType::Apply,
    ] {
        let cm = ConnectionManifest::new(ty, inc0.clone(), "arg1".to_owned(), inc1.clone());
        ignore(bp.connection_create(&cm));
        let con: Option<ConnectionIdentifier> = bp.connection_list(false)?.into_iter().find(|c| {
            c.source_identifier.name == "inc0" && c.destination_identifier.name == "inc1"
        });
        ignore(bp.connection_list(true));
        if let Some(con) = con {
            ignore(bp.connection_profile(&con));
            ignore(bp.process_execute(&inc0));
            ignore(bp.process_execute(&inc1));
            ignore(bp.connection_destroy(&con));
            ignore(bp.connection_destroy(&con));
            ignore(bp.connection_profile(&con));
        }
    }
    let cm = ConnectionManifest::new(
        ConnectionType::Unknown,
        inc0.clone(),
        "arg1".to_owned(),
        inc1.clone(),
    );
    ignore(bp.connection_create(&cm));
    let cm = ConnectionManifest::new(
        ConnectionType::Pull,
        unknown.clone(),
        "arg1".to_owned(),
        inc1.clone(),
    );
    ignore(bp.process_try_connect_to(&cm));
    ignore(bp.process_notify_connected_from(&cm));

    // Composite
    ignore(bp.composite_create(&composite(jvalue!({
        "type_name": "inc_twice",
        "body": {
            "process": "increment_process",
            "args": { "arg1": { "process": "increment_process" } }
        }
    }))));
    ignore(bp.composite_list());
    ignore(bp.composite_profile("inc_twice"));
    ignore(bp.composite_profile("nothing"));
    let t0 = bp.process_create(&ProcessManifest::new("inc_twice").name("t0"))?;
    ignore(bp.process_profile(&t0.identifier()));
    ignore(bp.process_call(&t0.identifier(), args("arg1", 1)));
    ignore(bp.composite_destroy("inc_twice"));
    ignore(bp.composite_create(&composite(jvalue!({
        "type_name": "add_twice",
        "containers": { "c": "example_container" },
        "body": {
            "process": "example_container_increment",
            "container": "c",
            "args": { "arg1": { "process": "inc_twice" } }
        }
    }))));
    let cc = bp.composite_container_create(&jvalue!({
        "name": "cc0",
        "slots": { "c": "c0" },
        "processes": [ { "type_name": "add_twice", "name": "a0" } ]
    }))?;
    ignore(bp.container_profile(&cc.identifier()));
    ignore(bp.container_destroy(&cc.identifier()));
    ignore(bp.composite_destroy("add_twice"));
    ignore(bp.process_destroy(&t0.identifier()));
    ignore(bp.composite_destroy("inc_twice"));

    // 型
    ignore(bp.type_list());
    ignore(bp.type_schema(&twist().identifier()));
    ignore(bp.type_schema("golden.geometry.Nothing"));

    // Transformations
    const H: f64 = std::f64::consts::FRAC_1_SQRT_2;
    let z90 = Quaternion::new(0.0, 0.0, H, H);
    let anchor = bp.container_create(
        &ContainerManifest::new("periodic_anchor").name("map"),
        CapsuleMap::new(),
    )?;
    ignore(
        bp.transform_create(
            &TransformManifest::new("map", "base0")
                .translation(Vector3::new(1.0, 0.0, 0.0))
                .rotation(z90),
        ),
    );
    ignore(bp.transform_create(
        &TransformManifest::new("base0", "camera0").translation(Vector3::new(0.1, 0.0, 0.3)),
    ));
    ignore(bp.transform_list());
    ignore(bp.anchor_list());
    ignore(bp.container_pose("camera0", "map"));
    ignore(bp.container_pose_from_system(
        "camera0",
        "map",
        Some("00000000-0000-4000-8000-000000000002"),
    ));
    let query: PoseStateQuery = serde_json::from_value(jvalue!({"identifier": "camera0"}))?;
    ignore(bp.container_pose_state(&query));
    ignore(bp.container_set_pose(
        "camera0",
        "map",
        &Pose::new(Vector3::new(1.0, 0.2, 0.3), z90),
    ));
    let tid = "transform://core://core/container/base0::part|core://core/container/camera0::part";
    ignore(bp.transform_profile(tid));
    ignore(bp.transform_profile_from_system(tid, Some("00000000-0000-4000-8000-000000000002")));
    ignore(bp.transform_update(tid, Some(Vector3::new(0.1, 0.0, 0.3)), None));
    ignore(bp.transform_update(tid, None, Some(z90)));
    ignore(bp.anchor_update("map"));
    ignore(bp.transformations_tree("map"));
    let listener = bp.pose_listener_create(&PoseListenerManifest::new("camera0", "rec0"))?;
    let lid = listener["identifier"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    ignore(bp.pose_listener_list());
    ignore(bp.pose_listener_profile(&lid));
    ignore(bp.pose_listener_destroy(&lid));
    ignore(bp.pose_listener_destroy(&lid));
    ignore(bp.transform_destroy(tid));
    ignore(bp.transform_destroy(tid));
    ignore(bp.container_pose("camera0", "map"));
    ignore(bp.container_destroy(&anchor.identifier()));
    Ok(())
}

/// エラーの文面を `<error>` にする (ブローカーをまたいで比べるとき)
#[cfg(test)]
fn without_error_text(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(without_error_text).collect()),
        Value::Object(m) => {
            let mut out = serde_json::Map::new();
            for (k, x) in m.iter() {
                let x = if k == "error" {
                    jvalue!("<error>")
                } else {
                    without_error_text(x)
                };
                out.insert(k.clone(), x);
            }
            Value::Object(out)
        }
        _ => v.clone(),
    }
}

/// a と b で最初に違う場所 (`.key[0]` の形)。同じなら None
pub fn first_difference(a: &Value, b: &Value, path: String) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys()) {
                match (x.get(k), y.get(k)) {
                    (Some(p), Some(q)) => {
                        if let Some(d) = first_difference(p, q, format!("{path}.{k}")) {
                            return Some(d);
                        }
                    }
                    _ => return Some(format!("{path}.{k} (only in one side)")),
                }
            }
            None
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Some(format!("{path} (length {} vs {})", x.len(), y.len()));
            }
            x.iter()
                .zip(y.iter())
                .enumerate()
                .find_map(|(i, (p, q))| first_difference(p, q, format!("{path}[{i}]")))
        }
        _ if a == b => None,
        _ => Some(format!("{path} ({a} vs {b})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(label: &str) -> Value {
        let path = golden_path(label);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        serde_json::from_str(&text).unwrap()
    }

    /// HTTP と C ABI の golden は、エラーの文面を除いて同じ (同じ要求を送り、同じ応答を返す)
    #[test]
    fn goldens_agree_across_brokers() {
        let http = without_error_text(&load("http"));
        let tcptest = without_error_text(&load("tcptest"));
        let (h, t) = (http.as_array().unwrap(), tcptest.as_array().unwrap());
        assert_eq!(h.len(), t.len(), "number of records");
        for (i, (a, b)) in h.iter().zip(t.iter()).enumerate() {
            if let Some(path) = first_difference(a, b, String::new()) {
                panic!("record #{i} differs between http.json and tcptest.json at {path}");
            }
        }
    }

    #[test]
    fn normalizer_replaces_uuids_in_order_of_appearance() {
        let mut n = Normalizer::new("http", 8000);
        let v = n.value(&jvalue!([
            "a 00000000-0000-4000-8000-00000000000A b",
            "00000000-0000-4000-8000-00000000000b",
            "00000000-0000-4000-8000-00000000000a"
        ]));
        assert_eq!(v, jvalue!(["<uuid:0>", "<uuid:1>", "a <uuid:0> b"]));
    }

    #[test]
    fn normalizer_replaces_broker_and_address() {
        let mut n = Normalizer::new("http", 8000);
        let v = n.value(&jvalue!({
            "id": "http://localhost:8000/process/a::b",
            "broker": "core://core/broker/127.0.0.1:8000::http",
            "type_name": "http",
            "port": 8000,
            "stamp": {"sec": 1, "nanosec": 2}
        }));
        assert_eq!(
            v,
            jvalue!({
                "id": "<broker>://<addr>/process/a::b",
                "broker": "core://core/broker/<addr>::<broker>",
                "type_name": "<broker>",
                "port": "<port>",
                "stamp": {"sec": "<time>", "nanosec": "<time>"}
            })
        );
    }
}
