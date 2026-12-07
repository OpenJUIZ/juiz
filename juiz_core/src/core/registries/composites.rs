//! Composite の登録 (issue #749)。
//!
//! Composite の Factory は、スロットが無ければ Process の登録所に、あれば ContainerProcess の登録所に入る。
//! ここでは両方の登録所をまたいで、Composite の登録・一覧・取り外しをする。

use juiz_sdk::anyhow::anyhow;
use juiz_sdk::manifests::CompositeManifest;

use super::{ContainerProcessRegistry, ProcessRegistry};
use crate::prelude::*;

/// 同じ type_name の Factory がもう一方の登録所にあればエラー
fn check_type_name_free(taken: bool, type_name: &str) -> JuizResult<()> {
    if taken {
        return Err(anyhow!(
            JuizError::FactoryOfSameTypeNameAlreadyExistsError {
                type_name: type_name.to_owned(),
            }
        ));
    }
    Ok(())
}

/// Container を含まない Composite の Factory を作って Process の登録所に入れる (issue #167)
///
/// 子は登録済みの ProcessFactory (先に登録した Composite を含む) から探す。
pub fn register(
    processes: &mut ProcessRegistry,
    container_processes: &ContainerProcessRegistry,
    composite: &CompositeManifest,
) -> JuizResult<ProcessFactoryPtr> {
    let type_name = composite.type_name.as_str();
    check_type_name_free(container_processes.has_factory(type_name), type_name)?;
    let pf =
        composite_process_factory_create(composite, |name| processes.factory(name).ok().cloned())?;
    processes.register_factory(type_name, pf.clone())?;
    log::info!("【作成】CompositeProcessFactory(type_name={type_name})");
    Ok(pf)
}

/// スロットを持つ Composite の Factory (CompositeContainerProcess の型) を作って
/// ContainerProcess の登録所に入れる (issue #168)
///
/// 子は登録済みの ProcessFactory (スロットを持たない Composite を含む) と ContainerProcessFactory から探す。
pub fn register_with_slots(
    processes: &ProcessRegistry,
    container_processes: &mut ContainerProcessRegistry,
    composite: &CompositeManifest,
) -> JuizResult<ContainerProcessFactoryPtr> {
    let type_name = composite.type_name.as_str();
    check_type_name_free(processes.has_factory(type_name), type_name)?;
    let cpf = composite_container_process_factory_create(composite, |name| {
        if let Ok(pf) = processes.factory(name) {
            return Some(CompositeChildFactory::Process(pf.clone()));
        }
        container_processes
            .factory(name)
            .ok()
            .map(|cpf| CompositeChildFactory::ContainerProcess(cpf.clone()))
    })?;
    container_processes.register_factory(type_name, cpf.clone())?;
    log::info!("【作成】CompositeContainerProcessFactory(type_name={type_name})");
    Ok(cpf)
}

/// スロット (`containers`) の有無で [`register`] か [`register_with_slots`] を選んで登録し、manifest を返す (issue #171)
pub fn register_any(
    processes: &mut ProcessRegistry,
    container_processes: &mut ContainerProcessRegistry,
    composite: &CompositeManifest,
) -> JuizResult<ProcessManifest> {
    if composite.containers.is_empty() {
        register(processes, container_processes, composite)?
            .lock()?
            .manifest()
    } else {
        register_with_slots(processes, container_processes, composite)?
            .lock()?
            .manifest()
    }
}

/// 登録済みの Composite の Factory の manifest (スロットの有無を問わず、型名の順)
pub fn manifests(
    processes: &ProcessRegistry,
    container_processes: &ContainerProcessRegistry,
) -> JuizResult<Vec<ProcessManifest>> {
    let mut manifests: Vec<ProcessManifest> = processes
        .factory_manifests()?
        .into_iter()
        .chain(container_processes.factory_manifests()?)
        .filter(|m| m.composition.is_some())
        .collect();
    manifests.sort_by(|a, b| a.type_name.cmp(&b.type_name));
    Ok(manifests)
}

/// Composite の Factory の manifest (issue #171)。Composite でない Factory なら [`JuizError::NotCompositeError`]
pub fn manifest(
    processes: &ProcessRegistry,
    container_processes: &ContainerProcessRegistry,
    type_name: &str,
) -> JuizResult<ProcessManifest> {
    let manifest = match processes.factory(type_name) {
        Ok(pf) => pf.lock()?.manifest()?,
        Err(_) => container_processes.factory(type_name)?.lock()?.manifest()?,
    };
    if manifest.composition.is_none() {
        return Err(anyhow!(JuizError::NotCompositeError {
            type_name: type_name.to_owned(),
        }));
    }
    Ok(manifest)
}

/// Composite の Factory の登録を外し、その manifest を返す (issue #171)
///
/// その型のインスタンス (Process / ContainerProcess) があるか、他の Composite が子として使っていれば
/// [`JuizError::CompositeInUseError`]。先にそちらを消す。Composite でない Factory は消せない。
pub fn deregister(
    processes: &mut ProcessRegistry,
    container_processes: &mut ContainerProcessRegistry,
    type_name: &str,
) -> JuizResult<ProcessManifest> {
    let manifest = manifest(processes, container_processes, type_name)?;
    let mut used_by = Vec::new();
    for p in processes
        .objects()
        .values()
        .chain(container_processes.objects().values())
    {
        if p.lock()?.profile()?.type_name == type_name {
            used_by.push(p.identifier().to_string());
        }
    }
    used_by.sort();
    for m in manifests(processes, container_processes)? {
        if let Some(composition) = m.composition.as_ref() {
            if m.type_name != type_name
                && composition
                    .body
                    .child_processes()
                    .iter()
                    .any(|p| *p == type_name)
            {
                used_by.push(format!("Composite({})", m.type_name));
            }
        }
    }
    if !used_by.is_empty() {
        return Err(anyhow!(JuizError::CompositeInUseError {
            type_name: type_name.to_owned(),
            used_by,
        }));
    }
    if processes.has_factory(type_name) {
        processes.deregister_factory(type_name)?;
    } else {
        container_processes.deregister_factory(type_name)?;
    }
    log::info!("【削除】Composite(type_name={type_name})");
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::registries::testing::*;
    use juiz_sdk::manifests::CompositeNode;

    fn registries() -> (ProcessRegistry, ContainerProcessRegistry) {
        let mut p = ProcessRegistry::new();
        p.register_factory("inc", increment_factory("inc")).unwrap();
        let mut cp = ContainerProcessRegistry::new();
        cp.register_factory("get_name", container_name_factory("get_name"))
            .unwrap();
        (p, cp)
    }

    /// inc(inc(arg1))
    fn twice(type_name: &str) -> CompositeManifest {
        CompositeManifest::new(
            type_name,
            CompositeNode::new("inc").arg_node("arg1", CompositeNode::new("inc")),
        )
    }

    #[test]
    fn register_list_and_deregister() {
        let (mut p, mut cp) = registries();
        let m = register_any(&mut p, &mut cp, &twice("twice")).unwrap();
        assert_eq!(m.type_name, "twice");
        assert!(m.composition.is_some());
        assert!(p.has_factory("twice"));
        let names: Vec<String> = manifests(&p, &cp)
            .unwrap()
            .into_iter()
            .map(|m| m.type_name)
            .collect();
        assert_eq!(names, vec!["twice"]);
        assert!(manifest(&p, &cp, "twice").is_ok());
        // Composite でない Factory は Composite として読めない・消せない
        assert!(manifest(&p, &cp, "inc").is_err());
        assert!(deregister(&mut p, &mut cp, "inc").is_err());
        deregister(&mut p, &mut cp, "twice").unwrap();
        assert!(!p.has_factory("twice"));
        assert!(manifests(&p, &cp).unwrap().is_empty());
    }

    #[test]
    fn same_type_name_as_container_process_is_rejected() {
        let (mut p, mut cp) = registries();
        assert!(register_any(&mut p, &mut cp, &twice("get_name")).is_err());
        assert!(!p.has_factory("get_name"));
    }

    #[test]
    fn composite_in_use_can_not_be_deregistered() {
        let (mut p, mut cp) = registries();
        register_any(&mut p, &mut cp, &twice("twice")).unwrap();
        // 子として使う Composite がある
        register_any(
            &mut p,
            &mut cp,
            &CompositeManifest::new(
                "four",
                CompositeNode::new("twice").arg_node("arg1", CompositeNode::new("twice")),
            ),
        )
        .unwrap();
        let e = deregister(&mut p, &mut cp, "twice").unwrap_err();
        assert!(
            e.to_string().contains("four") || format!("{e:?}").contains("four"),
            "{e:?}"
        );
        deregister(&mut p, &mut cp, "four").unwrap();
        // インスタンスがある
        let inst = p.create(&ProcessManifest::new("twice").name("t0")).unwrap();
        assert!(deregister(&mut p, &mut cp, "twice").is_err());
        p.destroy(&inst.identifier()).unwrap();
        deregister(&mut p, &mut cp, "twice").unwrap();
    }

    #[test]
    fn composite_instance_runs_children() {
        let (mut p, mut cp) = registries();
        register_any(&mut p, &mut cp, &twice("twice")).unwrap();
        let inst = p.create(&ProcessManifest::new("twice").name("t0")).unwrap();
        let out = inst
            .lock()
            .unwrap()
            .call(vec![("arg1", jvalue!(5))].into())
            .unwrap();
        assert_eq!(out.lock_as_value(|v| v.as_i64()).unwrap(), Some(7));
    }
}
