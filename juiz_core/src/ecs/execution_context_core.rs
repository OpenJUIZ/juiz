use std::sync::{atomic::AtomicI64, Arc, Mutex};
use std::time::{Duration, Instant};

use juiz_sdk::identifier::ProcessIdentifier;

use crate::prelude::*;
use crate::telemetry::{EcCycleObserver, EcSchedule};

/// 0.11 まではここで定義していた。型は [`super::execution_context_profile`] へ移した (issue #754)
pub use super::execution_context_profile::ExecutionContextState;

pub struct ExecutionContextCore {
    target_processes: Vec<ProcessPtr>,
    pub state: AtomicI64,
    /// 周期ごとの計測と EC の span (docs/spec/telemetry.md §6.5・§8.2)。ホストが置く。
    /// EC のプラグインから svc が呼ばれても、仮想関数でホストのコードが動く
    cycle_observer: Option<Arc<dyn EcCycleObserver>>,
}

impl ExecutionContextCore {
    pub fn new() -> Arc<Mutex<ExecutionContextCore>> {
        Arc::new(Mutex::new(ExecutionContextCore {
            target_processes: Vec::new(),
            state: AtomicI64::new(ExecutionContextState::STOPPED.to_i64()),
            cycle_observer: None,
        }))
    }

    /// 周期ごとの計測の口を置く (ExecutionContextRunner が作るときに置く)
    pub fn set_cycle_observer(&mut self, observer: Option<Arc<dyn EcCycleObserver>>) {
        self.cycle_observer = observer;
    }

    pub fn bind(&mut self, target_process: ProcessPtr) -> JuizResult<()> {
        self.target_processes.push(target_process);
        Ok(())
    }

    pub fn unbind(&mut self, target_process_id: ProcessIdentifier) -> JuizResult<()> {
        let mut remove_index: Option<usize> = None;
        for (i, p) in self.target_processes.iter().enumerate() {
            if target_process_id == p.identifier() {
                remove_index = Some(i);
            }
        }
        if let Some(index) = remove_index {
            let _pp = self.target_processes.remove(index);
        }
        Ok(())
    }

    pub fn state(&self) -> ExecutionContextState {
        ExecutionContextState::from(self.state.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// 古い名前。[`Self::state`] を使う (リファクタリング Step 8、issue #751)
    #[deprecated(since = "0.11.0", note = "use state")]
    pub fn get_state(&self) -> ExecutionContextState {
        self.state()
    }

    ///
    /// 実行コンテキストの周期処理のコア部分。この中でターゲットプロセスすべてのexecuteを呼ぶ。
    /// 周期の予定を持たない EC (main_loop_ec・one_shot_ec) が使う
    pub fn svc(&self) -> JuizResult<Value> {
        self.svc_with(None)
    }

    /// 予定の開始時刻 `scheduled` と周期 `period` を持つ EC (timer_ec) の svc。
    /// 予定からの遅れと、周期を超えたかを測る (docs/spec/telemetry.md §6.5・§8.2)
    pub fn svc_scheduled(&self, scheduled: Instant, period: Duration) -> JuizResult<Value> {
        self.svc_with(Some(EcSchedule { scheduled, period }))
    }

    fn svc_with(&self, schedule: Option<EcSchedule>) -> JuizResult<Value> {
        let _ec = crate::telemetry::ec_scope();
        let mut result = Ok(());
        let mut body = || {
            result = self
                .target_processes
                .iter()
                .try_for_each(|tp| tp.lock()?.execute().map(|_| ()));
        };
        match &self.cycle_observer {
            Some(o) => o.cycle(schedule, &mut body),
            None => body(),
        }
        result.map(|_| jvalue!({}))
    }

    pub fn profile(&self) -> JuizResult<Value> {
        Ok(jvalue!({
            "targets": self.target_processes.iter().map(|tp| { serde_json::to_value(tp.identifier()) }).collect::<serde_json::Result<Vec<Value>>>()?,
            "state": ExecutionContextState::from(self.state.load(std::sync::atomic::Ordering::SeqCst)).to_string()
        }))
    }
}
