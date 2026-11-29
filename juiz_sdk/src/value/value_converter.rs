use std::ffi::CStr;
use std::ffi::CString;

use super::converter_error::*;
use super::value::*;

#[no_mangle]
pub unsafe extern "C" fn value_is_int(value: *mut Value) -> bool {
    value.as_ref().unwrap().is_i64()
}

#[no_mangle]
pub unsafe extern "C" fn value_get_int(value: *mut Value, output: *mut i64) -> i64 {
    match value.as_ref().unwrap().as_i64() {
        Some(v) => {
            *output = v;
            JUIZ_OK
        }
        None => JUIZ_VALUE_TYPE_ERROR,
    }
}

#[no_mangle]
pub unsafe extern "C" fn value_is_uint(value: *mut Value) -> bool {
    value.as_ref().unwrap().is_u64()
}

#[no_mangle]
pub unsafe extern "C" fn value_get_uint(value: *mut Value, output: *mut u64) -> i64 {
    match value.as_ref().unwrap().as_u64() {
        Some(v) => {
            *output = v;
            JUIZ_OK
        }
        None => JUIZ_VALUE_TYPE_ERROR,
    }
}

#[no_mangle]
pub unsafe extern "C" fn value_is_float(value: *mut Value) -> bool {
    value.as_ref().unwrap().is_f64()
}

#[no_mangle]
pub unsafe extern "C" fn value_get_float(value: *mut Value, output: *mut f64) -> i64 {
    match value.as_ref().unwrap().as_f64() {
        Some(v) => {
            *output = v;
            JUIZ_OK
        }
        None => JUIZ_VALUE_TYPE_ERROR,
    }
}

#[no_mangle]
pub unsafe extern "C" fn value_is_bool(value: *mut Value) -> bool {
    value.as_ref().unwrap().is_boolean()
}

#[no_mangle]
pub unsafe extern "C" fn value_get_bool(value: *mut Value, output: *mut bool) -> i64 {
    match value.as_ref().unwrap().as_bool() {
        Some(v) => {
            *output = v;
            JUIZ_OK
        }
        None => JUIZ_VALUE_TYPE_ERROR,
    }
}

#[no_mangle]
pub unsafe extern "C" fn value_is_string(value: *mut Value) -> bool {
    value.as_ref().unwrap().is_string()
}

/// 文字列の先頭ポインタを返す。返す文字列は NUL 終端されていないので、
/// 長さも受け取れる value_get_string_with_len を使うこと。
/// 古いプラグインとのバイナリ互換のためだけに残している。
#[no_mangle]
pub unsafe extern "C" fn value_get_string(value: *mut Value, output: *mut *const u8) -> i64 {
    let mut len: usize = 0;
    match value_get_string_with_len(value, output, &mut len) {
        JUIZ_OK => 0,
        _ => -1,
    }
}

/// 文字列の先頭ポインタ (NUL 終端ではない) とバイト長を返す。
#[no_mangle]
pub unsafe extern "C" fn value_get_string_with_len(
    value: *mut Value,
    output: *mut *const u8,
    len: *mut usize,
) -> i64 {
    match value.as_ref().unwrap().as_str() {
        Some(s) => {
            *output = s.as_ptr();
            *len = s.len();
            JUIZ_OK
        }
        None => JUIZ_VALUE_TYPE_ERROR,
    }
}

#[no_mangle]
pub unsafe extern "C" fn value_is_object(value: *mut Value) -> bool {
    value.as_ref().unwrap().is_object()
}

#[no_mangle]
pub unsafe extern "C" fn value_object_get_value(
    value: *mut Value,
    key: *const std::os::raw::c_char,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    match obj.get_mut(CStr::from_ptr(key).to_str().unwrap()) {
        Some(v) => {
            return v;
        }
        None => {
            return std::ptr::null_mut();
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn value_object_set_null(
    value: *mut Value,
    key: *const std::os::raw::c_char,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    let keystr = CStr::from_ptr(key).to_str().unwrap().to_owned();
    obj.insert(keystr.clone(), Value::Null);
    obj.get_mut(&keystr).unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_object_set_int(
    value: *mut Value,
    key: *const std::os::raw::c_char,
    v: i64,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    let keystr = CStr::from_ptr(key).to_str().unwrap().to_owned();
    obj.insert(keystr.clone(), jvalue!(v));
    obj.get_mut(&keystr).unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_object_set_uint(
    value: *mut Value,
    key: *const std::os::raw::c_char,
    v: u64,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    let keystr = CStr::from_ptr(key).to_str().unwrap().to_owned();
    obj.insert(keystr.clone(), jvalue!(v));
    obj.get_mut(&keystr).unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_object_set_float(
    value: *mut Value,
    key: *const std::os::raw::c_char,
    v: f64,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    let keystr = CStr::from_ptr(key).to_str().unwrap().to_owned();
    // NaN・無限大は "NaN"・"Infinity"・"-Infinity" にする (datatype.md §4)
    obj.insert(keystr.clone(), crate::types::float_to_value(v));
    obj.get_mut(&keystr).unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_object_set_string(
    value: *mut Value,
    key: *const std::os::raw::c_char,
    v: *const std::os::raw::c_char,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    let keystr = CStr::from_ptr(key).to_str().unwrap().to_owned();
    // 値が UTF-8 でなくても panic しないよう、不正なバイトは置換文字にする
    obj.insert(
        keystr.clone(),
        jvalue!(CStr::from_ptr(v).to_string_lossy().as_ref()),
    );
    obj.get_mut(&keystr).unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_object_set_bool(
    value: *mut Value,
    key: *const std::os::raw::c_char,
    v: i64,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    let keystr = CStr::from_ptr(key).to_str().unwrap().to_owned();
    obj.insert(keystr.clone(), jvalue!(v != 0));
    obj.get_mut(&keystr).unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_is_array(value: *mut Value) -> bool {
    value.as_ref().unwrap().is_array()
}

#[no_mangle]
pub unsafe extern "C" fn value_array_foreach(
    value: *mut Value,
    callback: extern "C" fn(*mut std::ffi::c_void, *mut Value) -> (),
    arg: *mut std::ffi::c_void,
) -> i64 {
    let obj = value.as_mut().unwrap().as_array_mut().unwrap();
    for v in obj.iter_mut() {
        callback(arg, v);
    }
    JUIZ_OK
}

#[no_mangle]
pub unsafe extern "C" fn value_object_foreach(
    value: *mut Value,
    callback: extern "C" fn(*mut std::ffi::c_void, *const std::os::raw::c_char, *mut Value) -> (),
    arg: *mut std::ffi::c_void,
) -> i64 {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    for (k, v) in obj.iter_mut() {
        // key は callback の間だけ有効。callback から戻ったら解放する
        let key = CString::new(k.as_str()).unwrap();
        callback(arg, key.as_ptr(), v);
    }
    JUIZ_OK
}

#[no_mangle]
pub unsafe extern "C" fn value_object_set_empty_array(
    value: *mut Value,
    key: *const std::os::raw::c_char,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    let keystr = CStr::from_ptr(key).to_str().unwrap().to_owned();
    obj.insert(keystr.clone(), jvalue!([]));
    obj.get_mut(&keystr).unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_object_set_empty_object(
    value: *mut Value,
    key: *const std::os::raw::c_char,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_object_mut().unwrap();
    let keystr = CStr::from_ptr(key).to_str().unwrap().to_owned();
    obj.insert(keystr.clone(), jvalue!({}));
    obj.get_mut(&keystr).unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_array_push_null(value: *mut Value) -> *mut Value {
    let obj = value.as_mut().unwrap().as_array_mut().unwrap();
    obj.push(Value::Null);
    obj.last_mut().unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_array_push_int(value: *mut Value, v: i64) -> *mut Value {
    let obj = value.as_mut().unwrap().as_array_mut().unwrap();
    obj.push(jvalue!(v));
    obj.last_mut().unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_array_push_uint(value: *mut Value, v: u64) -> *mut Value {
    let obj = value.as_mut().unwrap().as_array_mut().unwrap();
    obj.push(jvalue!(v));
    obj.last_mut().unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_array_push_float(value: *mut Value, v: f64) -> *mut Value {
    let obj = value.as_mut().unwrap().as_array_mut().unwrap();
    obj.push(crate::types::float_to_value(v));
    obj.last_mut().unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_array_push_bool(value: *mut Value, v: i64) -> *mut Value {
    let obj = value.as_mut().unwrap().as_array_mut().unwrap();
    obj.push(jvalue!(v != 0));
    obj.last_mut().unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_array_push_string(
    value: *mut Value,
    v: *const std::os::raw::c_char,
) -> *mut Value {
    let obj = value.as_mut().unwrap().as_array_mut().unwrap();
    // 値が UTF-8 でなくても panic しないよう、不正なバイトは置換文字にする
    obj.push(jvalue!(CStr::from_ptr(v).to_string_lossy().as_ref()));
    obj.last_mut().unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_array_push_empty_object(value: *mut Value) -> *mut Value {
    let obj = value.as_mut().unwrap().as_array_mut().unwrap();
    obj.push(jvalue!({}));
    obj.last_mut().unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_array_push_empty_array(value: *mut Value) -> *mut Value {
    let obj = value.as_mut().unwrap().as_array_mut().unwrap();
    obj.push(jvalue!([]));
    obj.last_mut().unwrap()
}

#[no_mangle]
pub unsafe extern "C" fn value_is_null(value: *mut Value) -> bool {
    value.as_ref().unwrap().is_null()
}
