//! 接続の `case` で、上流のレコードの union の結果から枝を選ぶ (docs/spec/conditional-dataflow.md §10.2)

use crate::prelude::*;

/// 上流の結果 `value` が `case` の枝なら包みを外した中身を、そうでなければ値なし (§4.1) を返す。
///
/// - 鍵 1 つのオブジェクトで鍵が `case` と同じ → 中身。鍵の比較は完全名の文字列の一致だけ
/// - 鍵が違う → 値なし (この接続にとってだけ。上流の memo などには触らない)
/// - 値なし・null → 値なし
/// - それ以外 (包んでいない値、画像など) → 値なし。上流が型と違う値を返したので警告を出す
pub fn select_case(case: &str, value: CapsulePtr, connection: &str) -> CapsulePtr {
    if value.is_none_marked() || value.is_null() {
        return CapsulePtr::none_marked();
    }
    let selected = value.lock_as_value(|v| match v.as_object() {
        Some(obj) if obj.len() == 1 => {
            let (key, inner) = obj.iter().next().unwrap();
            Ok(if key == case {
                Some(inner.clone())
            } else {
                None
            })
        }
        _ => Err(()),
    });
    match selected {
        Ok(Ok(Some(inner))) => CapsulePtr::from(inner),
        Ok(Ok(None)) => CapsulePtr::none_marked(),
        _ => {
            log::warn!(
                "Connection({connection}): 上流の結果がレコードの union の値でないので、case ({case}) に合わないとして扱います"
            );
            CapsulePtr::none_marked()
        }
    }
}
