//! `process/pull` の応答での、値なしの運び方 (docs/spec/conditional-dataflow.md §4.6)
//!
//! `Capsule` の option はブローカーの種類によっては運ばれないので、応答の中身で表す。
//! どの種類のブローカーでも同じ形になる。

use crate::prelude::*;

/// 値なしを表す応答 `{"juiz.none": true}` のキー
const KEY: &str = "juiz.none";

/// 値なしなら応答の形にする。ほかの値 (印のない null も) はそのまま
pub(crate) fn encode(output: CapsulePtr) -> CapsulePtr {
    if output.is_none_marked() {
        jvalue!({ KEY: true }).into()
    } else {
        output
    }
}

/// 応答の形から、印の付いた値なしに戻す
pub(crate) fn decode(output: CapsulePtr) -> CapsulePtr {
    let is_none = output
        .lock_as_value(|v| {
            v.as_object()
                .is_some_and(|o| o.len() == 1 && o.get(KEY) == Some(&Value::Bool(true)))
        })
        .unwrap_or(false); // 画像など
    if is_none {
        CapsulePtr::none_marked()
    } else {
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_marked_null_becomes_none() {
        assert!(decode(encode(CapsulePtr::none_marked())).is_none_marked());
        for v in [jvalue!(null), jvalue!(1), jvalue!({ "juiz.none": 1 })] {
            let out = decode(encode(v.clone().into()));
            assert!(!out.is_none_marked());
            assert_eq!(out.lock_as_value(|o| o.clone()).unwrap(), v);
        }
    }
}
