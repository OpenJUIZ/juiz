//! 再帰の一覧でつながった System をたどる計画 (issue #559。issue #749 で core_broker.rs から分けた)

use super::*;

/// 再帰の一覧の計画 (issue #559)
pub(crate) struct WalkPlan {
    /// たどる相手 (つながった System の木の子) と、それぞれに渡す via
    pub(crate) targets: Vec<(SubSystemProxy, Vec<Uuid>)>,
    /// 木と通ってきた System の UUID 全部
    pub(crate) all: Vec<Uuid>,
    /// つながった System への BrokerProxy の (type_name, name)
    pub(crate) connected: Vec<(String, String)>,
}

impl WalkPlan {
    /// System の API (CLI が使う System::process_list など) が、ストアの BrokerProxy へ問い合わせるときの via。
    /// 木の子ならその via、木の子でないつながった System (ほかの子の下で出る) なら None (問い合わせない)、
    /// つながった System でない BrokerProxy (CLI からサーバーへなど) なら全部
    pub(crate) fn via_for(&self, bp: &dyn BrokerProxy) -> Option<Vec<Uuid>> {
        let key = (bp.type_name().to_owned(), bp.name().to_owned());
        for (ssp, via) in self.targets.iter() {
            let target = ssp.broker_proxy();
            let same = juiz_borrow(&target)
                .map(|t| t.type_name() == key.0 && t.name() == key.1)
                .unwrap_or(false);
            if same {
                return Some(via.clone());
            }
        }
        if self.connected.contains(&key) {
            return None;
        }
        Some(self.all.clone())
    }
}

impl CoreBroker {
    /// 再帰の一覧でたどる相手と、それぞれに渡す via (issue #559)。
    ///
    /// 先に [`SystemBrokerProxy::system_walk_via`] でつながった System の木 (深さ優先、同じ System は 1 度だけ) を作り、
    /// 木の子だけをたどる。子に渡す via は「木と通ってきた System の全部」から「その子の下の木」を除いたもの。
    /// 子はその via で自分の下の木だけをたどるので、輪があっても同じ System の一覧は 1 度しか出ない
    pub(super) fn list_walk_targets(&self) -> JuizResult<Vec<(SubSystemProxy, Vec<Uuid>)>> {
        Ok(self.walk_plan()?.targets)
    }

    /// recursive のときだけ [`Self::walk_plan`] を作る。そうでなければ空の計画 (via は空)
    pub(crate) fn walk_plan_if(&self, recursive: bool) -> JuizResult<WalkPlan> {
        if recursive {
            self.walk_plan()
        } else {
            Ok(WalkPlan {
                targets: Vec::new(),
                all: Vec::new(),
                connected: Vec::new(),
            })
        }
    }

    /// 再帰の一覧の計画 (issue #559)。[`Self::list_walk_targets`] を参照
    pub(crate) fn walk_plan(&self) -> JuizResult<WalkPlan> {
        let via = crate::brokers::walk::current_via();
        let tree = self.system_walk_via(&via)?;
        let mut all = via.clone();
        crate::brokers::walk::collect_tree_uuids(&tree, &mut all);
        let mut targets = Vec::new();
        for child in tree["children"].as_array().into_iter().flatten() {
            let Some(uuid) = child["uuid"].as_str().and_then(|u| Uuid::parse_str(u).ok()) else {
                continue;
            };
            let Some(ssp) = self.connected_systems().find(|s| s.uuid() == &uuid) else {
                continue;
            };
            let mut below = Vec::new();
            crate::brokers::walk::collect_tree_uuids(child, &mut below);
            let next_via = all.iter().filter(|u| !below.contains(u)).cloned().collect();
            targets.push((ssp.clone(), next_via));
        }
        let connected = self
            .connected_systems()
            .map(|s| -> JuizResult<(String, String)> {
                let bp = s.broker_proxy();
                let bp = juiz_borrow(&bp)?;
                Ok((bp.type_name().to_owned(), bp.name().to_owned()))
            })
            .collect::<JuizResult<Vec<_>>>()?;
        Ok(WalkPlan {
            targets,
            all,
            connected,
        })
    }

    /// 再帰の一覧で、相手 1 つ分を取る。via を置いて問い合わせ、失敗は警告にして空にする
    /// (止まっている System があっても一覧は出す、issue #559)
    pub(super) fn list_from<T>(
        ssp: &SubSystemProxy,
        next_via: &[Uuid],
        what: &str,
        f: impl FnOnce(&dyn BrokerProxy) -> JuizResult<Vec<T>>,
    ) -> Vec<T> {
        let bp = ssp.broker_proxy();
        let result =
            juiz_borrow(&bp).and_then(|bp| crate::brokers::walk::with_via(next_via, || f(&*bp)));
        match result {
            Ok(v) => v,
            Err(e) => {
                log::warn!(
                    "【{what}】つながった System({ssp})の一覧を取得できませんでした。エラーは({e})"
                );
                Vec::new()
            }
        }
    }
}
