//! 型付きの値の Rust の型 (`JuizType`、仕様 §11)

use std::collections::HashMap;

use anyhow::anyhow;
use base64::Engine;

use super::{type_error, DataType, TypeSchema};
use crate::prelude::*;

/// 遅延評価 (#3) でネイティブ値をそのまま渡してよいかの判定に使う型タグ (仕様 §12)
///
/// 3 つすべてが一致するときだけネイティブ値のまま渡す。`abi` は中身を解釈せず完全一致で比べる。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TypeTag {
    pub name: String,
    pub fingerprint: String,
    pub abi: String,
}

fn conversion_error(t: &DataType, reason: String) -> anyhow::Error {
    anyhow!(JuizError::ValueDoesNotMatchTypeError {
        type_name: t.display_name(),
        path: t.path_root(),
        reason,
    })
}

/// juiz の型を持つ Rust の型
///
/// 辞書 (仕様 §4) との変換、スキーマ、型の識別子を持つ。`#[derive(JuizType)]` で struct / enum に実装できる。
pub trait JuizType: Sized {
    /// この型のモデル
    fn data_type() -> DataType;

    /// `Option<Self>` の型のモデル。既定は [`DataType::optional`] (`["null", T]`、レコードの union なら `null` を先頭に足す)。
    /// juiz-idl が作るレコードの union は、JIDL に書いた `null` の位置を守るためにこれを上書きする (仕様 §3.5)
    fn optional_data_type() -> DataType {
        DataType::optional(Self::data_type())
    }

    /// 辞書の表記 (仕様 §4) にする。`to_value` はすべてのフィールドを出す
    fn to_value(&self) -> JuizResult<Value>;

    /// 辞書の表記 (仕様 §4) から読む
    fn from_value(value: &Value) -> JuizResult<Self>;

    /// manifest に載せる型参照
    fn type_schema() -> JuizResult<TypeSchema> {
        TypeSchema::from_data_type(&Self::data_type()).map_err(type_error)
    }

    /// 型の識別子 `<表示名>@sha256:<64 桁>` (仕様 §5.2)
    fn type_identifier() -> String {
        let t = Self::data_type();
        format!("{}@{}", t.display_name(), t.fingerprint())
    }

    /// ABI タグ (仕様 §12)。ネイティブ値で渡せる型だけが返す。既定は `None` (いつも辞書を通す)
    fn abi_tag() -> Option<String> {
        None
    }

    /// 遅延評価の型タグ (仕様 §12)。[`JuizType::abi_tag`] が `None` なら `None`
    fn type_tag() -> Option<TypeTag> {
        Self::abi_tag().map(|abi| {
            let t = Self::data_type();
            TypeTag {
                name: t.display_name(),
                fingerprint: t.fingerprint(),
                abi,
            }
        })
    }

    /// Process の戻り値にする
    fn into_capsule(self) -> JuizResult<Capsule> {
        Ok(self.to_value()?.into())
    }

    /// Process の引数から取り出す
    fn from_capsule_ptr(capsule: &CapsulePtr) -> JuizResult<Self> {
        capsule.lock_as_value(|v| Self::from_value(v))?
    }

    /// Process の引数を受け取る (`#[juiz_process]` 系のマクロが使う)。
    /// ネイティブ値で渡す型は、ほかに参照が無ければ値を移す ([`super::native_extract`])
    fn extract(capsule: CapsulePtr) -> JuizResult<Self> {
        Self::from_capsule_ptr(&capsule)
    }
}

/// レコードの union の値 (仕様 §4) を作る: `{"<完全名>": value}`。
/// juiz-idl の生成コードと `#[derive(JuizType)]` の union が使う
pub fn union_value(full_name: &str, value: Value) -> Value {
    let mut m = serde_json::Map::new();
    m.insert(full_name.to_owned(), value);
    Value::Object(m)
}

/// レコードの union の値を union の型 `t` で読み、(枝の完全名, 中身) を返す (仕様 §4)。
/// 鍵が別名でも枝の完全名にする。`null` や合わない値はエラー
pub fn union_branch_of(t: &DataType, value: &Value, path: &str) -> JuizResult<(String, Value)> {
    let read = super::read_value(t, value, path).map_err(type_error)?;
    match read {
        Value::Object(m) if m.len() == 1 => Ok(m.into_iter().next().unwrap()),
        other => Err(conversion_error(
            t,
            format!("expected a record of the union, found {other}"),
        )),
    }
}

macro_rules! impl_juiz_type_primitive {
    ($t:ty, $variant:ident, $read:expr) => {
        impl JuizType for $t {
            fn data_type() -> DataType {
                DataType::$variant
            }
            fn to_value(&self) -> JuizResult<Value> {
                Ok(jvalue!(*self))
            }
            fn from_value(value: &Value) -> JuizResult<Self> {
                super::check_value(&DataType::$variant, value).map_err(type_error)?;
                let read: fn(&Value) -> Option<$t> = $read;
                read(value).ok_or_else(|| {
                    conversion_error(&DataType::$variant, format!("cannot read {value}"))
                })
            }
        }
    };
}

impl_juiz_type_primitive!(bool, Boolean, |v| v.as_bool());
impl_juiz_type_primitive!(i32, Int, |v| v.as_i64().map(|i| i as i32));
impl_juiz_type_primitive!(i64, Long, |v| v.as_i64());

/// 浮動小数点数。NaN・無限大は辞書で "NaN"・"Infinity"・"-Infinity" (datatype.md §4)
macro_rules! impl_juiz_type_float {
    ($t:ty, $variant:ident) => {
        impl JuizType for $t {
            fn data_type() -> DataType {
                DataType::$variant
            }
            fn to_value(&self) -> JuizResult<Value> {
                Ok(super::float_to_value(*self as f64))
            }
            fn from_value(value: &Value) -> JuizResult<Self> {
                super::check_value(&DataType::$variant, value).map_err(type_error)?;
                super::float_of_value(value)
                    .map(|f| f as $t)
                    .ok_or_else(|| {
                        conversion_error(&DataType::$variant, format!("cannot read {value}"))
                    })
            }
        }
    };
}

impl_juiz_type_float!(f32, Float);
impl_juiz_type_float!(f64, Double);

impl JuizType for String {
    fn data_type() -> DataType {
        DataType::String
    }
    fn to_value(&self) -> JuizResult<Value> {
        Ok(self.as_str().into())
    }
    fn from_value(value: &Value) -> JuizResult<Self> {
        super::check_value(&DataType::String, value).map_err(type_error)?;
        Ok(value.as_str().unwrap().to_owned())
    }
}

/// `null` (JIDL の `void`)
impl JuizType for () {
    fn data_type() -> DataType {
        DataType::Null
    }
    fn to_value(&self) -> JuizResult<Value> {
        Ok(Value::Null)
    }
    fn from_value(value: &Value) -> JuizResult<Self> {
        super::check_value(&DataType::Null, value).map_err(type_error)
    }
    fn into_capsule(self) -> JuizResult<Capsule> {
        Ok(Capsule::empty())
    }
}

/// `any`
impl JuizType for Value {
    fn data_type() -> DataType {
        DataType::Any
    }
    fn to_value(&self) -> JuizResult<Value> {
        Ok(self.clone())
    }
    fn from_value(value: &Value) -> JuizResult<Self> {
        Ok(value.clone())
    }
    fn extract(capsule: CapsulePtr) -> JuizResult<Self> {
        capsule.extract_value()
    }
}

/// `bytes` (辞書では base64 の文字列)
impl JuizType for Vec<u8> {
    fn data_type() -> DataType {
        DataType::Bytes
    }
    fn to_value(&self) -> JuizResult<Value> {
        Ok(base64::engine::general_purpose::STANDARD
            .encode(self)
            .into())
    }
    fn from_value(value: &Value) -> JuizResult<Self> {
        let s = value.as_str().ok_or_else(|| {
            conversion_error(
                &DataType::Bytes,
                format!("expected a base64 string, found {value}"),
            )
        })?;
        base64::engine::general_purpose::STANDARD
            .decode(s)
            .map_err(|e| conversion_error(&DataType::Bytes, format!("not base64 ({e})")))
    }
}

/// `image`。辞書には入らないので、`Capsule::Image` で渡す
impl JuizType for DynamicImage {
    fn data_type() -> DataType {
        DataType::Image
    }
    fn to_value(&self) -> JuizResult<Value> {
        Err(conversion_error(
            &DataType::Image,
            "an image is not a dictionary value".to_owned(),
        ))
    }
    fn from_value(_value: &Value) -> JuizResult<Self> {
        Err(conversion_error(
            &DataType::Image,
            "an image is not a dictionary value".to_owned(),
        ))
    }
    fn into_capsule(self) -> JuizResult<Capsule> {
        Ok(self.into())
    }
    fn from_capsule_ptr(capsule: &CapsulePtr) -> JuizResult<Self> {
        capsule.lock_as_image(|img| img.clone())
    }
    fn extract(capsule: CapsulePtr) -> JuizResult<Self> {
        capsule.extract_image()
    }
}

/// `array<T>` (`Vec<u8>` は `bytes` なので、`u8` は `JuizType` にしない)
impl<T: JuizType> JuizType for Vec<T> {
    fn data_type() -> DataType {
        DataType::array(T::data_type())
    }
    fn to_value(&self) -> JuizResult<Value> {
        self.iter()
            .map(|e| e.to_value())
            .collect::<JuizResult<Vec<Value>>>()
            .map(Value::from)
    }
    fn from_value(value: &Value) -> JuizResult<Self> {
        let arr = value.as_array().ok_or_else(|| {
            conversion_error(
                &Self::data_type(),
                format!("expected an array, found {value}"),
            )
        })?;
        arr.iter().map(T::from_value).collect()
    }
}

/// `map<T>`
impl<T: JuizType> JuizType for HashMap<String, T> {
    fn data_type() -> DataType {
        DataType::map(T::data_type())
    }
    fn to_value(&self) -> JuizResult<Value> {
        let mut m = serde_json::Map::new();
        for (k, v) in self.iter() {
            m.insert(k.clone(), v.to_value()?);
        }
        Ok(Value::Object(m))
    }
    fn from_value(value: &Value) -> JuizResult<Self> {
        let m = value.as_object().ok_or_else(|| {
            conversion_error(
                &Self::data_type(),
                format!("expected an object, found {value}"),
            )
        })?;
        m.iter()
            .map(|(k, v)| Ok((k.clone(), T::from_value(v)?)))
            .collect()
    }
}

/// `T?`
impl<T: JuizType> JuizType for Option<T> {
    fn data_type() -> DataType {
        T::optional_data_type()
    }
    fn to_value(&self) -> JuizResult<Value> {
        match self {
            Some(v) => v.to_value(),
            None => Ok(Value::Null),
        }
    }
    fn from_value(value: &Value) -> JuizResult<Self> {
        if value.is_null() {
            Ok(None)
        } else {
            T::from_value(value).map(Some)
        }
    }
}
