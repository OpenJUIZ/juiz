use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use crate::prelude::*;
use juiz_sdk::{identifier::ConnectionIdentifier, connections::ConnectionProfile};
/// inlet.rs
///
///
///

pub struct Inlet {
    name: String,
    source_connections: Vec<Box<dyn SourceConnection>>,
    default_value: CapsulePtr,
    /// p_apply で拘束した値か、push で届いた値。
    ///
    /// ProcessPtr は RwLock なので、読み取りロックのまま別々のスレッドから同時に触られる
    /// (EC の周期実行・接続先からの push・profile の取得など)。RefCell だと二重借用で panic するので
    /// Mutex にする (issue #566)
    buffer: Mutex<Option<CapsulePtr>>,
    /// bind (p_apply) で値が設定されてから、まだ collect_value で読まれていないとき true
    updated: AtomicBool,
    /// 引数が省略可能 (`U?`) か。省略可能なら値なしを null として受け取り、短絡しない
    /// (docs/spec/conditional-dataflow.md §4.2・§4.3)
    optional: bool,
}

/// [`Inlet::collect`] の結果
pub(crate) struct Collected {
    /// 本体関数に渡す値
    pub value: CapsulePtr,
    /// 集める前に updated フラグが立っていたか (短絡したときに戻すため、§4.3)
    pub was_updated: bool,
    /// Pull の接続がエラーでないものすべてで値なしを返し、引数が省略可能でないので短絡するか (§4.3)
    pub short_circuit: bool,
}

impl std::fmt::Debug for Inlet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inlet")
            .field("name", &self.name)
            .field("default_value", &self.default_value)
            .field("buffer", &self.buffer)
            .finish()
    }
}

impl Inlet {
    /// 省略可能な引数 (`U?`) かを指定して作る (docs/spec/conditional-dataflow.md §4.2)
    pub fn new_with_optional(name: &str, default_value: Value, optional: bool) -> Inlet {
        Inlet {
            name: name.to_owned(),
            default_value: default_value.into(),
            source_connections: Vec::new(),
            buffer: Mutex::new(None),
            updated: AtomicBool::new(false),
            optional,
        }
    }

    /// buffer のロック。中身は Option の差し替えだけなので、毒されていても中身をそのまま使う
    fn lock_buffer(&self) -> MutexGuard<'_, Option<CapsulePtr>> {
        self.buffer.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn name(&self) -> &String {
        &self.name
    }

    pub fn source_connections(&self) -> &Vec<Box<dyn SourceConnection>> {
        return &self.source_connections;
    }

    /// 次の実行で使われる値 (p_apply で拘束した値か、push で届いた値)。
    /// まだ無いときと、値型でない (画像など) ときは None (issue #112)
    pub fn current_value(&self) -> Option<Value> {
        // Capsule のロックを buffer のロックの中で取らないよう、先に複製して放す
        let buffered = self.lock_buffer().clone();
        buffered.and_then(|c| c.lock_as_value(|v| v.clone()).ok())
    }

    /// 今バッファにある値 (p_apply で拘束した値か、push で届いた値)。
    ///
    /// current_value と違い画像なども返す。pull せず、updated フラグにも触らない (issue #83 の call_partial 用)
    pub fn buffered_value(&self) -> Option<CapsulePtr> {
        self.lock_buffer().clone()
    }

    pub fn is_updated(&self) -> JuizResult<bool> {
        if self.updated.load(Ordering::Acquire) {
            return Ok(true);
        }
        for sc in self.source_connections.iter() {
            // apply の上流は値を届けたときに updated フラグを立てるので、上流の is_updated は数えない。
            // 数えると、上流が一度も動いていない間は memo が使えず、apply の輪では is_updated が
            // 輪を回り続ける (docs/spec/conditional-dataflow.md §3.1)
            if sc.connection_type() == ConnectionType::Apply {
                continue;
            }
            match sc.is_source_updated() {
                Ok(false) => {}
                Ok(true) => return Ok(true),
                // 上流のある System が止まっているときなど。集め直して、pull の失敗と同じに前の値で動く
                // (docs/spec/conditional-dataflow.md §3.5)
                Err(e) => {
                    log::error!("Connection({}) の上流が新しいか確かめられません。{e}", sc.identifier());
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// `run_on: updated` の「新しい入力がある」か (docs/spec/conditional-dataflow.md §5.2)。
    ///
    /// updated フラグ (apply・`p_apply` で届いてまだ使っていない値) か、Pull の接続の上流の
    /// `is_updated`。push で届いた値と apply の上流は数えない
    pub(crate) fn has_new_input(&self) -> JuizResult<bool> {
        if self.updated.load(Ordering::Acquire) {
            return Ok(true);
        }
        for sc in self.source_connections.iter() {
            if sc.connection_type() != ConnectionType::Pull {
                continue;
            }
            match sc.is_source_updated() {
                Ok(false) => {}
                Ok(true) => return Ok(true),
                // 新しい入力は取れないので、数えない (docs/spec/conditional-dataflow.md §3.5)
                Err(e) => {
                    log::error!("Connection({}) の上流が新しいか確かめられません。{e}", sc.identifier());
                }
            }
        }
        Ok(false)
    }

    /// データを収集。
    ///
    /// まず全てのコネクションに対してpullでデータ収集を行う。
    /// 出力はself.bufferに保存されるため、あとからの接続が優先される。
    /// エラーはログは出すが無視する。
    /// 接続が無いか、全ての接続がPull型ではないか、もしくはPull型接続をpullしてもエラーがあった場合、
    /// self.bufferを確認する。bufferがNoneならばデフォルトの値を出力する。
    /// bufferにデータが残っていればそれを返す。
    ///
    /// 上流が値なし (docs/spec/conditional-dataflow.md §4) を返したときは、バッファを書き換えない。
    /// 引数が省略可能なら、印を外した null をふつうの値としてバッファに書く。
    /// エラーでない Pull の接続がすべて値なしで、引数が省略可能でなければ `short_circuit` を立てる (§4.3)
    pub(crate) fn collect(&self) -> Collected {
        log::trace!("Inlet({})::collect() called", self.name());
        let was_updated = self.updated.swap(false, Ordering::AcqRel);
        let mut pulled_value = false;
        let mut pulled_none = false;
        for sc in self.source_connections.iter() {
            // Push・Apply の接続は送り手が値を届けるので、ここでは何もしない
            if sc.connection_type() == ConnectionType::Pull {
                match sc.pull() {
                    Err(e) => {
                        log::error!("Pull data via Connection({}) in Inlet({})::collect() failed. Error: {:}", sc.identifier(), self.name(), e);
                    }
                    Ok(output) if output.is_none_marked() && !self.optional => {
                        // 値なし。バッファは前の値のまま
                        pulled_none = true;
                    }
                    Ok(output) => {
                        // 省略可能な引数には、値なしを印のない null として渡す (§4.6)
                        let output = if output.is_none_marked() {
                            CapsulePtr::from(Value::Null)
                        } else {
                            output
                        };
                        pulled_value = true;
                        // pull の間は buffer のロックを持たない (上流の実行は時間がかかることがある)
                        *self.lock_buffer() = Some(output);
                    }
                }
            }
        }
        // 一度のロックで読む (確かめてから読むまでの間に別スレッドが書いても食い違わない)
        let value = self
            .lock_buffer()
            .clone()
            .unwrap_or_else(|| self.default_value.clone());
        Collected {
            value,
            was_updated,
            short_circuit: pulled_none && !pulled_value,
        }
    }

    /// 短絡したときに、collect で下ろした updated フラグを戻す (§4.3)
    pub(crate) fn restore_updated(&self) {
        self.updated.store(true, Ordering::Release);
    }

    pub(crate) fn insert(&mut self, con: Box<dyn SourceConnection + 'static>) {
        self.source_connections.push(con);
    }

    /// コネクションを外し、外したもののプロファイルを返す
    pub(crate) fn remove(&mut self, id: &ConnectionIdentifier) -> Option<ConnectionProfile> {
        // 同じ名前の Process が別の System にもあることがあるので、まず ID が同じものを探す (issue #775)
        let index = self
            .source_connections
            .iter()
            .position(|c| c.identifier() == *id)
            .or_else(|| {
                self.source_connections
                    .iter()
                    .position(|c| c.identifier().is_same_connection(id))
            })?;
        Some(self.source_connections.remove(index).profile())
    }

    /// push 接続で届いた値をバッファに保存する。
    ///
    /// p_apply と同じバッファに書くので、後から来た値が次の execute で使われる (issue #70)。
    /// 届いた値ですぐ計算するため、updated フラグは立てない。
    pub fn store(&self, value: CapsulePtr) {
        *self.lock_buffer() = Some(value);
    }

    /// p_apply と apply 接続で値を拘束する。
    ///
    /// 中身は Mutex と AtomicBool だけなので &self で書ける (読み出しロックの apply_by から呼ぶ、
    /// docs/spec/conditional-dataflow.md §3.2)
    pub fn bind(&self, value: CapsulePtr) -> JuizResult<CapsulePtr> {
        // 後から設定した値で上書きし、次の invoke でメモを使わずに再計算させる (issue #18)
        *self.lock_buffer() = Some(value.clone());
        self.updated.store(true, Ordering::Release);
        Ok(value)
    }
}
