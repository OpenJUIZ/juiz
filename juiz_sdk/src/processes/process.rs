use crate::connection_identifier::ConnectionIdentifier;
use crate::connections::{
    ConnectionManifest, ConnectionProfile, DestinationConnection, SourceConnection,
};
use crate::manifests::ProcessProfile;
use crate::prelude::*;
use crate::process_identifier::ProcessIdentifier;
use mopa::mopafy;

use super::ProcessPtr;

pub type ProcessBodyFunctionType = fn(CapsuleMap) -> JuizResult<Capsule>;
pub type ProcessBodyFunctionTrait = dyn Fn(CapsuleMap) -> JuizResult<Capsule>;

pub trait Process: Send + Sync + mopa::Any + std::fmt::Debug + 'static {
    fn call(&self, _args: RequestMap) -> JuizResult<ResponsePtr>;

    /// 一部の引数だけを渡して呼び出す (issue #83)。
    ///
    /// 渡さなかった引数は inlet の今の値 (p_apply や push で保存された値) で補い、
    /// それも無ければ manifest の既定値で補う。call と同じく要求応答で、
    /// inlet のバッファは書き換えず、結果を下流へ push せず、Pull 型の接続も pull しない。
    fn call_partial(&self, _args: RequestMap) -> JuizResult<ResponsePtr> {
        Err(crate::anyhow::anyhow!(
            "call_partial is not supported by Process({})",
            self.identifier()
        ))
    }

    fn is_updated(&self) -> JuizResult<bool>;

    //fn is_updated_exclude(& self, inlet_name: &str) -> JuizResult<bool>;

    fn identifier(&self) -> ProcessIdentifier;

    fn profile(&self) -> JuizResult<ProcessProfile>;

    // fn profile_full(&self) -> JuizResult<Value>;
    /*
     * invokeは自身の入力側接続をすべてinvokeしてデータを収集した後に、収集したデータで自身をcallして結果を返す。
     * 出力はmemo化されるので、配下がupdateされなければメモを返す。
     * この方法は配下すべてに問い合わせが波及するので、updateされたかどうかをconnectionにpushする仕組みが必要
     * TODO:
     */
    fn invoke<'b>(&self) -> JuizResult<ResponsePtr>;

    //fn invoke_exclude<'b>(&self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr>;

    /*
     * executeは自信をinvokeしてから、自分の出力側接続先をすべてexecuteする。
     * memo化があるので自身を2度実行はしないはず (スレッドやマルチプロセスがあると問題があるので、invoke_excludeを実装すべきだ)
     * TODO:
     *
     * 自分の配下はinvokeによってinvokeされるが、配下の枝分かれ先はexecuteされない
     */
    fn execute(&self) -> JuizResult<ResponsePtr>;

    fn push_by(&self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr>;

    fn get_output(&self) -> ResponsePtr;

    fn notify_connected_from<'b>(
        &'b mut self,
        source: ProcessPtr,
        connection_manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile>;

    fn try_connect_to(
        &mut self,
        target: ProcessPtr,
        connection_manifest: &ConnectionManifest,
    ) -> JuizResult<ConnectionProfile>;

    fn source_connections(&self) -> JuizResult<Vec<&Box<dyn SourceConnection>>>;

    fn destination_connections(&self) -> JuizResult<Vec<&Box<dyn DestinationConnection>>>;

    /// コネクションを外す。外したコネクションのプロファイルを返し、見つからなければ None を返す。
    fn disconnect(
        &mut self,
        _connection_identifier: &ConnectionIdentifier,
    ) -> JuizResult<Option<ConnectionProfile>> {
        Ok(None)
    }

    fn p_apply(&mut self, arg_name: &str, value: CapsulePtr) -> JuizResult<CapsulePtr>;

    /// apply 接続で値を受け取る (docs/spec/conditional-dataflow.md §3)。
    ///
    /// inlet のバッファに入れて updated フラグを立てるだけで、実行しない。
    /// apply は輪 (A -> B -> A) や自分自身への接続になることがあるので、読み出しロックで呼ぶ (§3.2)
    fn apply_by(&self, _arg_name: &str, _value: CapsulePtr) -> JuizResult<CapsulePtr> {
        Err(crate::anyhow::anyhow!(
            "apply_by is not supported by Process({})",
            self.identifier()
        ))
    }

    fn purge(&mut self) -> JuizResult<()>;

    fn openapi_spec(&self) -> JuizResult<Value>;
}

mopafy!(Process);
