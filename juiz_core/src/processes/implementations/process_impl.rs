use juiz_sdk::anyhow;
use juiz_sdk::connection_identifier::ConnectionIdentifier;
use juiz_sdk::manifests::ProcessProfile;
use juiz_sdk::process_identifier::ProcessIdentifier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::connections::{ConnectionFactory, ConnectionFactoryImpl};
use crate::prelude::*;

use juiz_sdk::connections::{
    ConnectionManifest, ConnectionProfile, DestinationConnection, SourceConnection,
};
use juiz_sdk::utils::{check_manifest_before_call, fill_default_arguments};

//use crate::value::CapsuleMap;
use super::inlet::Inlet;
use super::outlet::Outlet;
use crate::processes::{ProcessBodyFunctionTrait, ProcessBodyFunctionType};
use crate::telemetry::{self, ProcessMark, ProcessOperation, ProcessSpanInfo};
//use crate::manifests::ProcessManifest;

pub struct ProcessImpl {
    // core: ObjectCore,
    /// インスタンスの manifest。呼び出し前の検査と既定値の補いに使う
    /// (docs/spec/manifest-profile.md §3 の 2)。profile は問い合わせのたびに manifest と状態から作る
    manifest: ProcessManifest,
    function: Arc<ProcessBodyFunctionTrait>,
    /// 受け取ったカプセルをそのまま返す関数 (Topic が使う)。あれば function の代わりに呼ぶ
    passthrough_function: Option<Arc<dyn Fn(CapsuleMap) -> JuizResult<CapsulePtr> + 'static>>,
    identifier: ProcessIdentifier,
    outlet: Outlet,
    inlets: Vec<Inlet>,
    connection_factory: Box<dyn ConnectionFactory + 'static>,
    /// 戻り値が省略可能 (`T?`) か。null を返したら値なしにする (docs/spec/conditional-dataflow.md §4.1)
    output_optional: bool,
    /// 直近の結果が値なしだったか (§4.4)。読み出しロックのまま書くので AtomicBool
    last_output_none: AtomicBool,
    /// span の名前と属性 (docs/spec/telemetry.md §6.2)。feature otel が無ければ大きさ 0
    span_info: ProcessSpanInfo,
}

impl std::fmt::Debug for ProcessImpl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessImpl")
            .field("manifest", &self.manifest)
            .field("identifier", &self.identifier)
            .field("outlet", &self.outlet)
            .field("inlets", &self.inlets)
            .finish()
    }
}

// pub fn argument_manifest(process_manifest: &ProcessManifest) -> &Vec<ArgumentManifest> {//JuizResult<&Map<String, Value>>{
//     // obj_get_obj(process_manifest, "arguments")
//     &process_manifest.arguments
// }

// pub fn process_from_clousure(manif: ProcessManifest, func: impl Fn(CapsuleMap) -> JuizResult<Capsule> + 'static, connection_factory: Box<impl ConnectionFactory + 'static>) -> JuizResult<impl Process> {
//     ProcessImpl::new_from_clousure(manif, func, connection_factory)
// }

fn _process_from_clousure_new_with_class_name(
    class_name: JuizObjectClass,
    manif: ProcessManifest,
    func: impl Fn(CapsuleMap) -> JuizResult<Capsule> + 'static,
    connection_factory: Box<impl ConnectionFactory + 'static>,
) -> JuizResult<impl Process> {
    ProcessImpl::new_from_clousure_and_class_name(class_name, manif, func, connection_factory)
}

fn process_new_with_connection_factory(
    manif: ProcessManifest,
    func: ProcessBodyFunctionType,
    connection_factory: Box<impl ConnectionFactory + 'static>,
) -> JuizResult<impl Process> {
    ProcessImpl::new_from_fn(manif, func, connection_factory)
}

pub fn process_new(
    manif: ProcessManifest,
    func: ProcessBodyFunctionType,
) -> JuizResult<impl Process> {
    process_new_with_connection_factory(manif, func, Box::new(ConnectionFactoryImpl::new()))
}

impl ProcessImpl {
    pub(crate) fn new_from_clousure_and_class_name(
        class_name: JuizObjectClass,
        manif: ProcessManifest,
        func: impl Fn(CapsuleMap) -> JuizResult<Capsule> + 'static,
        connection_factory: Box<impl ConnectionFactory + 'static>,
    ) -> JuizResult<Self> {
        ProcessImpl::new_from_clousure_ref_and_class_name(
            class_name,
            manif,
            Arc::new(func),
            connection_factory,
        )
    }

    pub(crate) fn new_from_clousure_ref_and_class_name(
        _class_name: JuizObjectClass,
        manifest: ProcessManifest,
        func: Arc<dyn Fn(CapsuleMap) -> JuizResult<Capsule> + 'static>,
        connection_factory: Box<impl ConnectionFactory + 'static>,
    ) -> JuizResult<Self> {
        log::trace!("【呼出】ProcessImpl::new_from_clousure_ref_and_class_name(manifest={manifest:})が呼ばれました");
        // 名前の無い manifest (インスタンスの manifest でないもの) はここでエラーにする
        let process_profile: ProcessProfile = manifest.clone().try_into()?;
        log::debug!("ProcessImplオブジェクト (prof={process_profile:}) を作成します。");
        let identifier = manifest.identifier()?;
        Ok(Self {
            //core: ObjectCore::create(class_name, manifest.type_name.clone(), manifest.name.as_ref().unwrap()),
            function: func,
            passthrough_function: None,
            span_info: ProcessSpanInfo::new(&manifest, &identifier),
            identifier, //identifier_from_manifest("core", "core", "Process", &manifest)?,
            outlet: Outlet::new(manifest.name.as_ref().unwrap().as_str(), manifest.use_memo),
            inlets: Self::create_inlets(&manifest),
            output_optional: crate::types::is_optional_schema(manifest.output_schema.as_ref()),
            last_output_none: AtomicBool::new(false),
            manifest,
            connection_factory,
        })
    }

    /// カプセルを複製せずに返す関数で Process を作る。Topic は受け取った画像などを
    /// 中身を複製せずに購読者へ渡す (docs/spec/large-data.md §5)
    pub(crate) fn new_passthrough_with_class_name(
        class_name: JuizObjectClass,
        manifest: ProcessManifest,
        func: impl Fn(CapsuleMap) -> JuizResult<CapsulePtr> + 'static,
        connection_factory: Box<impl ConnectionFactory + 'static>,
    ) -> JuizResult<Self> {
        let mut p = ProcessImpl::new_from_clousure_and_class_name(
            class_name,
            manifest,
            |_| Ok(Capsule::empty()),
            connection_factory,
        )?;
        p.passthrough_function = Some(Arc::new(func));
        Ok(p)
    }

    /// Topic の Process にする。span は `topic.publish` / `topic.receive` になる (docs/spec/telemetry.md §6.4)
    pub(crate) fn with_topic_span(mut self, topic_name: &str) -> Self {
        self.span_info = ProcessSpanInfo::new_topic(topic_name);
        self
    }

    pub fn new_with_class(
        class_name: JuizObjectClass,
        manif: ProcessManifest,
        func: ProcessBodyFunctionType,
        connection_factory: Box<impl ConnectionFactory + 'static>,
    ) -> JuizResult<Self> {
        // log::trace!("ProcessImpl::new_with_class(manifest={manif:})が呼ばれました");
        // log::debug!("ProcessImplオブジェクトを作成します。");
        ProcessImpl::new_from_clousure_and_class_name(class_name, manif, func, connection_factory)
    }

    pub fn new_from_fn(
        manif: ProcessManifest,
        func: ProcessBodyFunctionType,
        connection_factory: Box<impl ConnectionFactory + 'static>,
    ) -> JuizResult<Self> {
        Self::new_with_class(
            JuizObjectClass::Process("ProcessImpl"),
            manif,
            func,
            connection_factory,
        )
    }

    // pub fn new_from_clousure(manif: ProcessManifest, func: impl Fn(CapsuleMap) -> JuizResult<Capsule> + 'static, connection_factory: Box<impl ConnectionFactory + 'static>) -> JuizResult<Self> {
    //     ProcessImpl::new_from_clousure_and_class_name(JuizObjectClass::Process("ProcessImpl"), manif, func, connection_factory)
    // }

    pub fn new_from_clousure_ref(
        manif: ProcessManifest,
        func: Arc<dyn Fn(CapsuleMap) -> JuizResult<Capsule> + 'static>,
        connection_factory: Box<impl ConnectionFactory + 'static>,
    ) -> JuizResult<Self> {
        ProcessImpl::new_from_clousure_ref_and_class_name(
            JuizObjectClass::Process("ProcessImpl"),
            manif,
            func,
            connection_factory,
        )
    }

    fn create_inlets(manifest: &ProcessManifest) -> Vec<Inlet> {
        manifest
            .arguments
            .iter()
            .map(|v| {
                Inlet::new_with_optional(
                    v.name.as_str(),
                    v.default.clone(),
                    crate::types::is_optional_schema(v.schema.as_ref()),
                )
            })
            .collect::<Vec<Inlet>>()
    }

    #[allow(unused)]
    pub fn inlet(&self, name: &str) -> JuizResult<&Inlet> {
        self.inlets
            .iter()
            .find(|inlet| (*inlet).name() == name)
            .ok_or_else(|| {
                anyhow::Error::from(JuizError::CanNotFindError {
                    target: format!("Process::Inlet({name})"),
                })
            })
    }

    pub fn inlet_mut(&mut self, name: &str) -> JuizResult<&mut Inlet> {
        self.inlets
            .iter_mut()
            .find(|inlet| (*inlet).name() == name)
            .ok_or_else(|| {
                anyhow::Error::from(JuizError::CanNotFindError {
                    target: format!("Process::Inlet({name})"),
                })
            })
    }

    /// invoke のときに inlet から入力データを集める。
    ///
    /// `exclude` の引数は集めずに、渡した値を使う (後段の source_connection から push されたとき)。
    /// 短絡するとき (docs/spec/conditional-dataflow.md §4.3) は、集めるときに下ろした updated フラグを
    /// 戻して None を返す
    fn collect_inputs(&self, exclude: Option<(&str, &CapsulePtr)>) -> Option<CapsuleMap> {
        log::trace!("【呼出】ProcessImpl({}).collect_inputs()", &self.identifier);
        let mut values: Vec<(String, CapsulePtr)> = Vec::with_capacity(self.inlets.len());
        let mut lowered: Vec<&Inlet> = Vec::new();
        let mut short_circuit = false;
        for inlet in self.inlets.iter() {
            if let Some((arg_name, arg_value)) = exclude {
                if inlet.name() == arg_name {
                    values.push((arg_name.to_owned(), arg_value.clone()));
                    continue;
                }
            }
            let c = inlet.collect();
            if c.was_updated {
                lowered.push(inlet);
            }
            short_circuit |= c.short_circuit;
            values.push((inlet.name().clone(), c.value));
        }
        if short_circuit {
            log::debug!(
                "ProcessImpl({}): 上流が値なしなので短絡します",
                &self.identifier
            );
            // apply・p_apply で届いた値はまだ使っていないので「新しい」ままにする
            for inlet in lowered {
                inlet.restore_updated();
            }
            return None;
        }
        log::trace!("【完了】ProcessImpl({}).collect_inputs()", &self.identifier);
        Some(values.into())
    }

    /// `run_on: updated` の「新しい入力がある」か (docs/spec/conditional-dataflow.md §5.2)。
    /// memo が空なことは数えない
    fn has_new_input(&self) -> JuizResult<bool> {
        for inlet in self.inlets.iter() {
            if inlet.has_new_input()? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 集めた入力で本体を呼び、結果を outlet の memo に書く。
    ///
    /// 短絡したとき (入力が None) と、省略可能な戻り値の本体が null を返したときは値なしを返し、
    /// memo は書き換えない (docs/spec/conditional-dataflow.md §4.1・§4.4)
    fn run(&self, inputs: Option<CapsuleMap>) -> JuizResult<CapsulePtr> {
        let Some(args) = inputs else {
            self.span_info.mark(ProcessMark::OutputNone);
            self.last_output_none.store(true, Ordering::Release);
            return Ok(CapsulePtr::none_marked());
        };
        let output = self.call(args)?;
        if self.output_optional && output.is_null() {
            log::debug!(
                "ProcessImpl({}): 戻り値が null なので値なしにします",
                &self.identifier
            );
            self.span_info.mark(ProcessMark::OutputNone);
            self.last_output_none.store(true, Ordering::Release);
            return Ok(CapsulePtr::none_marked());
        }
        self.last_output_none.store(false, Ordering::Release);
        Ok(self.outlet.set_value(output))
    }
}

/// Process の入口の中身。trait の入口は span を作ってからここを呼ぶ (docs/spec/telemetry.md §6.2)
impl ProcessImpl {
    fn call_body(&self, args: RequestMap) -> JuizResult<ResponsePtr> {
        log::trace!("【呼出】ProcessImpl({:})::call({args})", self.identifier());
        // 省かれた引数は manifest の既定値で補う (issue #265)
        let args = fill_default_arguments(&self.manifest, args);
        check_manifest_before_call(&self.manifest, &args)?;
        let result = match self.passthrough_function.as_ref() {
            Some(f) => f(args),
            None => (self.function)(args).map(|v| v.into()),
        };
        result
            .and_then(|v| {
                log::trace!("【完了】ProcessImpl({:})::call()", self.identifier());
                Ok(v)
            })
            .or_else(|e| {
                log::error!(
                    "【失敗】PRocessImpl({:})::call()。エラーは({e:?})。",
                    self.identifier()
                );
                Err(e)
            })
    }

    fn call_partial_body(&self, args: RequestMap) -> JuizResult<ResponsePtr> {
        log::trace!(
            "【呼出】ProcessImpl({:})::call_partial({args})",
            self.identifier()
        );
        let mut args = args;
        for inlet in self.inlets.iter() {
            if args.get(inlet.name()).is_ok() {
                continue;
            }
            if let Some(v) = inlet.buffered_value() {
                args.insert(inlet.name().clone(), v);
            }
        }
        self.call(args)
    }

    fn is_updated_body(&self) -> JuizResult<bool> {
        log::trace!("【呼出】ProcessImpl({})::is_updated()", self.identifier());
        // 一度も値を出していない Process が値なしを返し続けても、毎回 updated にならないようにする。
        // use_memo: false なら memo はいつも空なので、今のとおり毎回 updated (conditional-dataflow.md §4.4)
        if self.outlet.memo().is_empty()?
            && (!self.manifest.use_memo || !self.last_output_none.load(Ordering::Acquire))
        {
            log::trace!("メモが空です。アップデートが必須です。");
            return Ok(true);
        }
        for inlet in self.inlets.iter() {
            if inlet.is_updated()? {
                log::trace!(
                    "インレット ({}) がアップデートされたようです。",
                    inlet.name()
                );
                return Ok(true);
            }
        }
        log::trace!("【完了】ProcessImpl({})::is_updated()", self.identifier());
        Ok(false)
    }

    fn invoke_body(&self) -> JuizResult<ResponsePtr> {
        log::trace!("【呼出】Processimpl({})::invoke()", self.identifier());
        if self.is_updated()? {
            log::debug!(
                "【invoke】memoが空か、updatedフラグが立ったので、コネクタからデータ収集します。"
            );
            self.run(self.collect_inputs(None))
                .and_then(|v| {
                    log::trace!("【完了】Processimpl({})::invoke()", self.identifier());
                    Ok(v)
                })
                .or_else(|e| {
                    log::error!(
                        "【失敗】ProcessImpl({})::invoke()。エラーは({e})",
                        self.identifier()
                    );
                    Err(e)
                })
        } else if self.last_output_none.load(Ordering::Acquire) {
            // 前の値を「今回の値」として下流に渡さない (conditional-dataflow.md §4.4)
            log::debug!("【invoke】直近の結果が値なしなので、値なしを返します。");
            Ok(CapsulePtr::none_marked())
        } else {
            log::debug!("【invoke】memoが有効です。memoを使います。");
            self.span_info.mark(ProcessMark::MemoHit);
            log::trace!("【完了】Processimpl({})::invoke()", self.identifier());
            Ok(self.outlet.memo().clone())
        }
    }

    /// invokeをするが、inletのうちarg_nameで指定されるものに関してはデータ収集を行わずに引数valueとして受け取った値を入力として使う
    ///
    /// これは後段のsource_connectionからpushされた場合に使う。
    ///
    //fn invoke_exclude<'b>(&self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr> {
    //    log::trace!("Processimpl({})::invoke_exclude(arg_name={}) called", self.identifier(), arg_name);
    //    // invoke_excludeは後ろからpushされた時にのみ呼ばれるので、必ず引数はupdateされている。なのでcallする。
    //    return Ok(self.outlet.set_value(self.call(self.collect_values_exclude(arg_name, value))?));
    //}

    fn execute_body(&self) -> JuizResult<ResponsePtr> {
        log::trace!("【呼出】Processimpl({})::execute()", self.identifier());
        // run_on: updated で新しい入力がなければ何もしない。本体を呼ばず、memo も
        // last_output_none も変えず、下流へ送り直さない (docs/spec/conditional-dataflow.md §5.3)
        if self.manifest.run_on_value() == RunOn::Updated && !self.has_new_input()? {
            log::trace!(
                "【完了】Processimpl({})::execute()。新しい入力がないので何もしません。",
                self.identifier()
            );
            self.span_info.mark(ProcessMark::Skipped);
            return Ok(CapsulePtr::none_marked());
        }
        self.outlet.push(
            self.invoke()
                .and_then(|v| {
                    log::trace!("【完了】Processimpl({})::execute()", self.identifier());
                    Ok(v)
                })
                .or_else(|e| {
                    log::trace!(
                        "【失敗】Processimpl({})::execute()。エラーは({e})",
                        self.identifier()
                    );
                    Err(e)
                })?,
        )
    }

    fn push_by_body(&self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr> {
        log::trace!("【呼出】ProcessImpl::push_by({}) called", self.identifier());
        self.inlet(arg_name)?.store(value.clone());
        let v = self.run(self.collect_inputs(Some((arg_name, &value))))?;
        self.outlet.push(v)
    }
}

impl Process for ProcessImpl {
    fn profile(&self) -> JuizResult<ProcessProfile> {
        // インスタンスの manifest に、引数ごとの今の値 (拘束値) を添える (issue #112)
        let mut profile: ProcessProfile = self.manifest.clone().try_into()?;
        for inlet in self.inlets.iter() {
            profile.set_argument_value(inlet.name(), inlet.current_value());
        }
        profile.last_output_none = self.last_output_none.load(Ordering::Acquire);
        Ok(profile)
    }

    fn call(&self, args: RequestMap) -> JuizResult<ResponsePtr> {
        let span = telemetry::process_span(&self.span_info, ProcessOperation::Call);
        let r = self.call_body(args);
        span.record(&r);
        r
    }

    /// 渡されなかった引数を inlet のバッファの値で補って call する (issue #83)。
    ///
    /// バッファにも無い引数は call の中で manifest の既定値で補われる (issue #265)。
    /// バッファは書き換えず、Pull 型の接続も pull せず、結果は outlet に書かず下流へも push しない。
    fn call_partial(&self, args: RequestMap) -> JuizResult<ResponsePtr> {
        let span = telemetry::process_span(&self.span_info, ProcessOperation::CallPartial);
        let r = self.call_partial_body(args);
        span.record(&r);
        r
    }

    fn is_updated(&self) -> JuizResult<bool> {
        self.is_updated_body()
    }

    /// invokeする
    ///
    /// inletから入力を受け取ってcallをして、出力を得る。無事に出力が得られたらmemoに書き込む。
    fn invoke<'b>(&'b self) -> JuizResult<ResponsePtr> {
        let span = telemetry::process_span(&self.span_info, ProcessOperation::Invoke);
        let r = self.invoke_body();
        span.record(&r);
        r
    }

    fn execute(&self) -> JuizResult<ResponsePtr> {
        let span = telemetry::process_span(&self.span_info, ProcessOperation::Execute);
        let r = self.execute_body();
        span.record(&r);
        r
    }

    fn push_by(&self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr> {
        let span = telemetry::process_span(&self.span_info, ProcessOperation::PushBy);
        let r = self.push_by_body(arg_name, value);
        span.record(&r);
        r
    }

    fn get_output(&self) -> ResponsePtr {
        self.outlet.memo().clone()
    }

    fn notify_connected_from(
        &mut self,
        source: ProcessPtr,
        connection_manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!(
            "【呼出】ProcessImpl(id={:}).notify_connected_from(source=Process())",
            self.identifier()
        );
        let _id = self.identifier().clone();
        let con = self
            .connection_factory
            .create_source_connection(source, connection_manifest.clone());
        self.inlet_mut(&connection_manifest.arg_name)?.insert(con);
        log::trace!(
            "【完了】ProcessImpl(id={:}).notify_connected_from(source=Process())",
            self.identifier()
        );
        Ok(connection_manifest.clone().into())
    }

    fn try_connect_to(
        &mut self,
        destination: ProcessPtr,
        connection_manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile> {
        log::trace!(
            "【呼出】ProcessImpl(id={:}).try_connect_to(destination=Process())",
            self.identifier()
        );
        // let destination_id = destination.identifier().clone();
        let con = self
            .connection_factory
            .create_destination_connection(destination, connection_manifest.clone());
        self.outlet.insert(con);
        log::trace!(
            "【完了】ProcessImpl(id={:}).try_connect_to(destination=Process())",
            self.identifier()
        );
        Ok(connection_manifest.clone().into())
    }

    fn source_connections(&self) -> JuizResult<Vec<&Box<dyn SourceConnection>>> {
        Ok(self
            .inlets
            .iter()
            .map(|inlet| inlet.source_connections())
            .flatten()
            .collect::<Vec<&Box<dyn SourceConnection>>>())
    }

    fn destination_connections(&self) -> JuizResult<Vec<&Box<dyn DestinationConnection>>> {
        self.outlet.destination_connections()
    }

    fn disconnect(
        &mut self,
        connection_identifier: &ConnectionIdentifier,
    ) -> JuizResult<Option<ConnectionProfile>> {
        log::trace!(
            "【呼出】ProcessImpl({})::disconnect({connection_identifier})",
            self.identifier()
        );
        // 自分自身に繋いだコネクションは入力側と出力側の両方にあるので、両方から外す
        let from_inlet = self
            .inlets
            .iter_mut()
            .find_map(|inlet| inlet.remove(connection_identifier));
        let from_outlet = self.outlet.remove(connection_identifier);
        Ok(from_inlet.or(from_outlet))
    }

    fn p_apply(&mut self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr> {
        self.apply_by(arg_name, value)
    }

    fn apply_by(&self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr> {
        log::trace!(
            "【呼出】ProcessImpl({})::apply_by({arg_name})",
            self.identifier()
        );
        self.inlet(arg_name)?.bind(value)
    }

    fn purge(&mut self) -> JuizResult<()> {
        log::trace!("【呼出】ProcessImpl({})::purge()", self.identifier());
        Ok(())
    }

    fn identifier(&self) -> ProcessIdentifier {
        self.identifier.clone()
    }

    fn openapi_spec(&self) -> JuizResult<Value> {
        log::trace!("【呼出】ProcessImpl({})::openapi_spec()", self.identifier());
        // 引数の辞書と戻り値のスキーマ (issue #197、仕様 datatype.md §23.3)
        Ok(crate::types::openapi::process_openapi_spec(&self.manifest))
    }
}

impl Drop for ProcessImpl {
    fn drop(&mut self) {
        log::info!("ProcessImpl({})::drop() called", self.identifier());
        log::trace!("ProcessImpl({})::drop() exit", self.identifier());
    }
}

unsafe impl Send for ProcessImpl {}

unsafe impl Sync for ProcessImpl {}
