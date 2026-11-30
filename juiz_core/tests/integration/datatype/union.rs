//! レコードの union の戻り値 (datatype.md §3.5・§7.2 の規則 10、条件付きデータフロー Step 5.1 #700)
//!
//! - 省略可能な union を返す Process から、`null` の枝のない union の引数へは push・pull・apply でつながる
//!   (値なしは送られないので `null` の枝は数えない)。レコードの引数へは `case` が無いのでつながらない
//! - 戻り値の `null` は `T?` と同じく値なし (push は送らず、`last_output_none` が立つ)
//!
//! プラグインは使わず、型付きの manifest の Factory をテストの中で登録する (type_check.rs と同じ)。
use juiz_core::prelude::*;
use juiz_sdk::{
    connections::ConnectionManifest,
    types::{DataType, RecordField, RecordType, TypeSchema},
};

fn hold() -> DataType {
    DataType::Record(
        RecordType::new("t.nav", "Hold").field(RecordField::new("reason", DataType::String)),
    )
}

fn relocalize() -> DataType {
    DataType::Record(
        RecordType::new("t.nav", "Relocalize").field(RecordField::new("hint", DataType::Double)),
    )
}

fn action() -> DataType {
    DataType::record_union(vec![relocalize(), hold()]).unwrap()
}

fn schema(t: DataType) -> TypeSchema {
    TypeSchema::from_data_type(&t).unwrap()
}

/// 引数 which が "hold" なら Hold、"none" なら値なし
fn decide(args: CapsuleMap) -> JuizResult<Capsule> {
    let which = args.get("which")?.lock_as_value(|v| v.as_str().map(|s| s.to_owned()))?;
    Ok(match which.as_deref() {
        Some("hold") => jvalue!({"t.nav.Hold": {"reason": "busy"}}).into(),
        _ => Value::Null.into(),
    })
}

fn echo(args: CapsuleMap) -> JuizResult<Capsule> {
    Ok(args.get("v")?.lock_as_value(|v| v.clone())?.into())
}

fn register(system: &System) -> JuizResult<()> {
    let factories: Vec<(ProcessManifest, fn(CapsuleMap) -> JuizResult<Capsule>)> = vec![
        (
            ProcessManifest::new("decide")
                .add_object_arg("which", "", jvalue!("hold"))
                .set_output_schema(Some(schema(DataType::optional(action()))))?,
            decide,
        ),
        (
            ProcessManifest::new("read_action")
                .use_memo(true)
                .add_typed_arg("v", "", schema(action()), Value::Null)?,
            echo,
        ),
        (
            ProcessManifest::new("read_hold")
                .use_memo(true)
                .add_typed_arg("v", "", schema(hold()), Value::Null)?,
            echo,
        ),
    ];
    let mut cb = system.core_broker().lock_mut()?;
    for (manifest, function) in factories {
        let type_name = manifest.type_name.clone();
        let pf = process_factory_create(manifest, function)?;
        cb.worker_mut()
            .store_mut()
            .processes
            .register_factory(&type_name, pf)?;
    }
    Ok(())
}

fn create(system: &System, type_name: &str, name: &str) -> JuizResult<ProcessPtr> {
    system
        .core_broker()
        .lock_mut()?
        .worker_mut()
        .create_process_ref(&ProcessManifest::new(type_name).name(name))
}

fn connect(
    system: &System,
    connection_type: ConnectionType,
    src: &ProcessPtr,
    dst: &ProcessPtr,
) -> JuizResult<()> {
    let manifest = ConnectionManifest::new(
        connection_type,
        src.identifier(),
        "v".to_owned(),
        dst.identifier(),
    );
    system
        .core_broker()
        .lock_mut()?
        .connection_create(&manifest)
        .map(|_| ())
}

#[test]
fn optional_union_return_and_connections() -> JuizResult<()> {
    crate::common::logger::init();
    System::new(jvalue!({
        "name": "union_test",
        "option": { "http_broker": { "start": false } },
    }))?
    .setup()?
    .run_and_do_once(|system| {
        register(system)?;
        let d = create(system, "decide", "d0")?;
        let read = create(system, "read_action", "ra0")?;
        let read_hold = create(system, "read_hold", "rh0")?;

        // null の枝は数えないので、null のない union の引数へつながる
        connect(system, ConnectionType::Push, &d, &read)?;
        // union とレコードは辞書の包みが違うのでつながらない (case は Step 5.2)
        let e = connect(system, ConnectionType::Push, &d, &read_hold)
            .expect_err("a union cannot be read as a record")
            .downcast::<JuizError>()
            .expect("JuizError");
        assert!(
            matches!(e, JuizError::TypeIncompatibleError { .. }),
            "{e}"
        );

        // 値があれば完全名で包んだまま送る
        d.lock()?.execute()?;
        let got = read.lock()?.get_output().lock_as_value(|v| v.clone())?;
        assert_eq!(got, jvalue!({"t.nav.Hold": {"reason": "busy"}}));
        assert!(!d.lock()?.profile()?.last_output_none);

        // null は値なし (push は送らない)
        d.lock_mut()?.p_apply("which", jvalue!("none").into())?;
        assert!(d.lock()?.execute()?.is_none_marked());
        assert!(d.lock()?.profile()?.last_output_none);
        let got = read.lock()?.get_output().lock_as_value(|v| v.clone())?;
        assert_eq!(got, jvalue!({"t.nav.Hold": {"reason": "busy"}}));

        // pull でも同じくつながる
        let read2 = create(system, "read_action", "ra1")?;
        connect(system, ConnectionType::Pull, &d, &read2)?;
        Ok(())
    })
}
