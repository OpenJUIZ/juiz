//! 接続の扱い (issue #749)。
//!
//! 接続は両端の Process が持つので、接続だけの登録所は無い。ここでは Process の一覧から接続を集めたり探したりする。

use std::collections::HashMap;

use juiz_sdk::connection_identifier::ConnectionIdentifier;
use juiz_sdk::connections::ConnectionProfile;

use crate::prelude::*;

/// `processes` が持つ接続の profile (入力側・出力側の両方。同じ接続は 1 つにまとめる)
pub fn profiles<'a>(
    processes: impl Iterator<Item = &'a ProcessPtr>,
) -> JuizResult<Vec<ConnectionProfile>> {
    let mut map: HashMap<String, ConnectionProfile> = HashMap::new();
    for p in processes {
        let p = p.lock()?;
        for c in p.source_connections()? {
            map.insert(c.identifier().into(), c.profile());
        }
        for c in p.destination_connections()? {
            map.insert(c.identifier().into(), c.profile());
        }
    }
    Ok(map.into_values().collect())
}

/// `process` の入力側の接続から `id` を探す
pub fn find_in_sources(
    process: &ProcessPtr,
    id: &ConnectionIdentifier,
) -> JuizResult<Option<ConnectionProfile>> {
    Ok(process
        .lock()?
        .source_connections()?
        .into_iter()
        .find(|c| c.identifier() == *id)
        .map(|c| c.profile()))
}

/// `process` の出力側の接続から `id` を探す
pub fn find_in_destinations(
    process: &ProcessPtr,
    id: &ConnectionIdentifier,
) -> JuizResult<Option<ConnectionProfile>> {
    Ok(process
        .lock()?
        .destination_connections()?
        .into_iter()
        .find(|c| c.identifier() == *id)
        .map(|c| c.profile()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::connection_builder::connection_builder;
    use crate::core::registries::testing::*;
    use crate::core::registries::ProcessRegistry;
    use juiz_sdk::connections::ConnectionManifest;

    #[test]
    fn profiles_are_collected_once_and_found_from_both_ends() {
        let mut r = ProcessRegistry::new();
        r.register_factory("inc", increment_factory("inc")).unwrap();
        let a = r.create(&ProcessManifest::new("inc").name("a")).unwrap();
        let b = r.create(&ProcessManifest::new("inc").name("b")).unwrap();
        assert!(profiles(r.objects().values()).unwrap().is_empty());
        let m = ConnectionManifest::new(
            ConnectionType::Push,
            a.identifier(),
            "arg1".to_owned(),
            b.identifier(),
        );
        let created = connection_builder::connect(a.clone(), b.clone(), &m).unwrap();
        let id: ConnectionIdentifier = created.clone().into();
        // 両端に同じ接続があっても 1 つ
        let list = profiles(r.objects().values()).unwrap();
        assert_eq!(list.len(), 1);
        assert!(find_in_sources(&b, &id).unwrap().is_some());
        assert!(find_in_destinations(&a, &id).unwrap().is_some());
        assert!(find_in_sources(&a, &id).unwrap().is_none());
    }
}
