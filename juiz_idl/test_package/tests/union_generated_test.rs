//! レコードの union の生成コードのテスト (datatype.md §3.5・§4・§11.1、条件付きデータフロー Step 5.1 #700)

use juiz_idl_test_package::robot::geometry::{Point2D, Pose2D};
use juiz_idl_test_package::robot::nav::{
    Action, DecideAgainResult, Hold, Plan, PlanHolds, PlanNext, Relocalize,
};
use juiz_idl_test_package::robot::other;
use juiz_sdk::prelude::*;

/// 同じ形の `#[derive(JuizType)]` (JIDL と derive の指紋は一致しなければならない、仕様 §11)
mod derived {
    use juiz_idl_test_package::robot::nav::{Hold, Relocalize};
    use juiz_sdk::prelude::*;

    #[derive(Clone, Debug, PartialEq, JuizType)]
    pub enum Action {
        Relocalize(Relocalize),
        Hold(Hold),
    }
}

/// 雛形 (robot.nav.skeleton.rs) と同じ関数。マクロが作る manifest を processes.json と比べる
mod skeleton {
    use juiz_idl_test_package::robot::nav::{Action, DecideAgainResult, PlanNext};
    use juiz_sdk::prelude::*;

    #[juiz_component_process(typed = "all")]
    pub fn decide(distance: f64) -> JuizResult<Option<Action>> {
        let _ = distance;
        Ok(None)
    }

    #[juiz_component_process(typed = "all")]
    pub fn decide_again(previous: Option<PlanNext>) -> JuizResult<Option<DecideAgainResult>> {
        let _ = previous;
        Ok(None)
    }

    pub fn manifests() -> Vec<ProcessManifest> {
        vec![decide_manifest(), decide_again_manifest()]
    }
}

fn relocalize() -> Relocalize {
    Relocalize {
        hint: Pose2D {
            position: Point2D { x: 1.0, y: 2.0 },
            theta: 0.5,
            frame: "map".to_owned(),
            comment: None,
        },
    }
}

#[test]
fn union_values_are_wrapped_by_full_name() {
    let a = Action::Relocalize(relocalize());
    let v = a.to_value().unwrap();
    assert_eq!(
        v,
        jvalue!({"robot.nav.Relocalize": {"hint": {
            "position": {"x": 1.0, "y": 2.0}, "theta": 0.5, "frame": "map", "comment": null}}})
    );
    assert_eq!(Action::from_value(&v).unwrap(), a);
    // 別名の鍵でも読め、足りないフィールドは既定値で埋める
    assert_eq!(
        Action::from_value(&jvalue!({"robot.nav.Wait": {}})).unwrap(),
        Action::Hold(Hold {
            reason: "busy".to_owned()
        })
    );
    // 包んでいない値・null・知らない鍵は読めない
    assert!(Action::from_value(&jvalue!({"reason": "x"})).is_err());
    assert!(Action::from_value(&Value::Null).is_err());
    assert!(Action::from_value(&jvalue!({"Hold": {}})).is_err());
    // null の枝は Option
    assert_eq!(Option::<Action>::from_value(&Value::Null).unwrap(), None);
    assert_eq!(Option::<Action>::None.to_value().unwrap(), Value::Null);
}

#[test]
fn union_types_match_jidl() {
    // Action は null を除いた union、Option<Action> は宣言のとおり null が先頭
    assert_eq!(
        Action::data_type().display_name(),
        "union { robot.nav.Relocalize, robot.nav.Hold }"
    );
    assert_eq!(
        Option::<Action>::data_type().display_name(),
        "union { null, robot.nav.Relocalize, robot.nav.Hold }"
    );
    // derive と同じ指紋
    assert_eq!(Action::type_identifier(), derived::Action::type_identifier());
    assert_eq!(
        Option::<Action>::type_identifier(),
        Option::<derived::Action>::type_identifier()
    );
    let d = derived::Action::Hold(Hold {
        reason: "x".to_owned(),
    });
    let v = d.to_value().unwrap();
    assert_eq!(v, jvalue!({"robot.nav.Hold": {"reason": "x"}}));
    assert_eq!(derived::Action::from_value(&v).unwrap(), d);
    // 名前空間だけが違う同名のレコードは、名前空間を前に付けた変種
    let h = PlanHolds::RobotOtherHold(other::Hold { seconds: 3 });
    assert_eq!(
        h.to_value().unwrap(),
        jvalue!({"robot.other.Hold": {"seconds": 3}})
    );
    // 雛形の manifest は processes.json のシグネチャと一致する
    let out_dir = env!("OUT_DIR");
    let s = std::fs::read_to_string(format!("{out_dir}/robot.nav.processes.json")).unwrap();
    let sig: Value = serde_json::from_str(&s).unwrap();
    for (i, m) in skeleton::manifests().iter().enumerate() {
        let p = &sig["processes"][i];
        assert_eq!(p["type_name"], jvalue!(m.type_name));
        assert_eq!(
            serde_json::to_value(m.output_schema.as_ref().unwrap()).unwrap(),
            p["output_schema"]
        );
        for (j, a) in m.arguments.iter().enumerate() {
            assert_eq!(
                serde_json::to_value(a.schema.as_ref().unwrap()).unwrap(),
                p["arguments"][j]["schema"]
            );
            assert_eq!(a.type_name.as_str(), p["arguments"][j]["type_name"]);
        }
    }
    let _ = DecideAgainResult::Relocalize(relocalize());
}

#[test]
fn record_with_union_fields() {
    // 足りないフィールドは既定値 (最初の枝の値を完全名で包んだもの)
    let plan = Plan::from_value(&jvalue!({})).unwrap();
    assert_eq!(
        plan.next,
        PlanNext::Hold(Hold {
            reason: "start".to_owned()
        })
    );
    assert_eq!(plan.later, None);
    assert!(plan.holds.is_empty());
    let plan = Plan {
        next: PlanNext::Relocalize(relocalize()),
        later: Some(Action::Hold(Hold {
            reason: "wait".to_owned(),
        })),
        holds: vec![
            PlanHolds::RobotNavHold(Hold {
                reason: "a".to_owned(),
            }),
            PlanHolds::RobotOtherHold(other::Hold { seconds: 1 }),
        ],
    };
    let v = plan.to_value().unwrap();
    assert_eq!(v["later"], jvalue!({"robot.nav.Hold": {"reason": "wait"}}));
    assert_eq!(v["holds"][1], jvalue!({"robot.other.Hold": {"seconds": 1}}));
    assert_eq!(Plan::from_value(&v).unwrap(), plan);
    // 書き出した .avsc と同じ型
    let out_dir = env!("OUT_DIR");
    let avsc = std::fs::read_to_string(format!("{out_dir}/robot.nav.Plan.avsc")).unwrap();
    assert_eq!(
        TypeSchema::from_avro_str(&avsc).unwrap(),
        Plan::type_schema().unwrap()
    );
}
