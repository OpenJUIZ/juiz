use std::collections::HashMap;

use crate::prelude::*;
use juiz_sdk::{identifier::ConnectionIdentifier, connections::ConnectionProfile};

pub struct Outlet {
    name: String,
    destination_connections: HashMap<String, Box<dyn DestinationConnection>>,
    output_memo: CapsulePtr,
    use_memo: bool,
}

impl std::fmt::Debug for Outlet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Outlet")
            .field("name", &self.name)
            .field("output_memo", &self.output_memo)
            .field("use_memo", &self.use_memo)
            .finish()
    }
}

impl Outlet {
    pub fn new(name: &str, use_memo: bool) -> Outlet {
        log::trace!("Outlet()::new(use_memo='{}') called", use_memo);
        Outlet {
            name: name.to_owned(),
            destination_connections: HashMap::new(),
            output_memo: Capsule::empty().into(),
            use_memo: use_memo,
        }
    }

    /// コネクションを足す。キーはコネクションの識別子なので、同じ名前の引数へ別々の Process に
    /// つないでも上書きしない (今までは引数名がキーで、Topic の subscribe 側が 1 つしか残らなかった、issue #193)
    pub(crate) fn insert(&mut self, con: Box<dyn DestinationConnection + 'static>) -> () {
        let key: String = con.identifier().into();
        self.destination_connections.insert(key, con);
    }

    /// コネクションを外し、外したもののプロファイルを返す
    pub(crate) fn remove(&mut self, id: &ConnectionIdentifier) -> Option<ConnectionProfile> {
        // 同じ名前の Process が別の System にもあることがあるので、まず ID が同じものを探す (issue #775)
        let exact: String = id.clone().into();
        if let Some(c) = self.destination_connections.remove(&exact) {
            return Some(c.profile());
        }
        let key = self
            .destination_connections
            .iter()
            .find(|(_name, c)| c.identifier().is_same_connection(id))?
            .0
            .clone();
        self.destination_connections
            .remove(&key)
            .map(|c| c.profile())
    }

    pub(crate) fn destination_connections(
        &self,
    ) -> JuizResult<Vec<&Box<dyn DestinationConnection>>> {
        let mut v: Vec<&Box<dyn DestinationConnection>> = Vec::new();
        for c in self.destination_connections.values() {
            v.push(c);
        }
        Ok(v)
    }

    pub(crate) fn memo(&self) -> CapsulePtr {
        self.output_memo.clone() //.borrow()
    }

    /// 出力バッファー (memo) にデータを書き込む
    pub(crate) fn set_value(&self, capsule: CapsulePtr) -> CapsulePtr {
        log::trace!("Outlet({})::set_value()が呼ばれました。", self.name);
        if self.use_memo {
            log::trace!("【set_value】use_memoがtrueなのでmemoにします。");
            self.output_memo.replace(capsule);
        } else {
            log::debug!("【set_value】use_memoがfalseです。値は消費されます。");
            return capsule;
        }
        self.memo()
    }

    /// 出力を出力接続 (DestinationConnection) に投げる
    ///
    pub fn push(&self, output: CapsulePtr) -> JuizResult<CapsulePtr> {
        log::trace!("Outlet({})::push()が呼ばれました。", self.name);
        for (_name, dc) in self.destination_connections.iter() {
            let cp = dc.profile();
            log::debug!("【push】DestinationConnection ({cp}) があります。pushします。");
            let _ = dc.push(output.clone())?;
        }
        log::trace!("【push】が成功しました。");
        return Ok(output);
    }
}
