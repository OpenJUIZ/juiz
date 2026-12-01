//! 大きなデータを生バイトのまま送るフレーム形式 (方式 A、docs/spec/large-data.md §3)
//!
//! 1 回の要求または応答を、JSON のヘッダと 0 個以上の本体からなる 1 つのバイト列にする。
//! 画像は PNG にせず画素をそのまま、要素の多い数の配列は JSON の数値の列にせず生バイトで送る。
//! IPC ブローカー (#233) が使い、qmp ブローカー (#234) も同じ形式を使う。
//!
//! ```text
//! "JZF1" | u32 header_len | header (UTF-8 JSON) | u64 body_len0 | body0 | u64 body_len1 | body1 | ...
//! ```
//!
//! 数はすべてリトルエンディアン。送り手は画像の画素を別のバッファに複製せずに書き、
//! 受け手は本体を最終的な `DynamicImage` / `Vec` の領域へ直接読み込む (§3.6)。

use std::collections::HashMap;
use std::io::{self, Read, Write};

use anyhow::anyhow;
use image::ImageBuffer;
use serde_json::{self, Map, Number};
use serde::{Deserialize, Serialize};

use crate::prelude::*;

mod parts;
pub use parts::{keep_spare_image, take_spare_image, FrameReceiver, SPARE_IMAGES_MAX};

/// フレームの先頭の 4 バイト。形式とその版を表す
pub const MAGIC: [u8; 4] = *b"JZF1";

/// ヘッダの長さの上限の既定値 (64 MiB)
pub const DEFAULT_MAX_HEADER_BYTES: u64 = 64 << 20;

/// 1 フレームの合計 (ヘッダ + 本体) の上限の既定値 (1 GiB)。manifest の max_frame_bytes で変えられる
pub const DEFAULT_MAX_FRAME_BYTES: u64 = 1 << 30;

/// 数の配列を本体に出す要素の数の下限
pub const MIN_ARRAY_BODY_COUNT: usize = 1024;

/// フレームの種類
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FrameKind {
    Request,
    Response,
    Error,
}

/// 本体の説明 (§3.4)。知らないキーは読み飛ばす
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum BodyDesc {
    Image {
        width: u32,
        height: u32,
        format: String,
        stride: u64,
        /// 本体が共有メモリにあるときの場所 (B、§6.4)。このとき body_len は 0
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shm: Option<ShmRef>,
    },
    Array {
        dtype: String,
        count: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shm: Option<ShmRef>,
    },
}

/// 共有メモリのリングの中の本体の場所 (B、docs/spec/large-data.md §6.4)
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ShmRef {
    /// 領域の UUID
    pub region: String,
    pub slot: u32,
    /// 書き終わりの seq (2n)
    pub seq: u64,
    pub len: u64,
}

impl BodyDesc {
    pub fn shm(&self) -> Option<&ShmRef> {
        match self {
            BodyDesc::Image { shm, .. } | BodyDesc::Array { shm, .. } => shm.as_ref(),
        }
    }

    pub fn set_shm(&mut self, r: Option<ShmRef>) {
        match self {
            BodyDesc::Image { shm, .. } | BodyDesc::Array { shm, .. } => *shm = r,
        }
    }

    /// 本体のバイト数。説明が正しくなければエラー
    pub fn body_len(&self) -> JuizResult<u64> {
        expected_body_len(self).map_err(|m| anyhow!(m))
    }
}

/// エラー応答の内容。受け手は JuizError::BrokerProxyRemoteError にする
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct FrameError {
    #[serde(default)]
    pub class_name: String,
    #[serde(default)]
    pub function_name: String,
    #[serde(default)]
    pub message: String,
}

/// フレームのヘッダ (§3.2)
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct FrameHeader {
    pub id: u64,
    pub kind: FrameKind,
    /// 要求の CapsuleMap の param。method_name (小文字)・class_name・function_name を必ず含む
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<HashMap<String, String>>,
    /// 要求の CapsuleMap の map。値はカプセルの表し方 (§3.3)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<Map<String, Value>>,
    /// 応答のカプセルの表し方
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// 応答のカプセルのオプション
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bodies: Vec<BodyDesc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<FrameError>,
    /// 呼び出し元 Container の ContainerPose の口 (`JuizPosePort` のアドレス)。
    /// Rust プラグインの C ABI でホストがコンテナプロセスを呼ぶときだけ付ける
    /// (docs/spec/rust-plugin-abi.md §8.4、transformations.md §12.3)。IPC・qmp では使わない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose_port: Option<u64>,
    /// 呼ぶ側のトレースの文脈 (docs/spec/telemetry.md §7.3)。要求 (`kind: request`) にだけ付ける。
    /// 受け手は応答に付いていても読まない。プラグインは中を見ずに運ぶ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<FrameTrace>,
}

/// ヘッダの `trace` (docs/spec/telemetry.md §7.3)。W3C Trace Context の文字列をそのまま持つ。
/// 知らない中のキー (後で足すかもしれない baggage など) は読み飛ばす
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct FrameTrace {
    pub traceparent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracestate: Option<String>,
}

impl FrameHeader {
    pub fn new(id: u64, kind: FrameKind) -> Self {
        FrameHeader {
            id,
            kind,
            param: None,
            map: None,
            result: None,
            option: None,
            bodies: Vec::new(),
            error: None,
            pose_port: None,
            trace: None,
        }
    }
}

/// 画像の画素形式 (§3.4 の表)。(名前, 1 画素のバイト数, 1 チャンネルのバイト数)
fn image_format_of(img: &DynamicImage) -> JuizResult<(&'static str, u64, u64)> {
    use DynamicImage::*;
    Ok(match img {
        ImageLuma8(_) => ("l8", 1, 1),
        ImageLumaA8(_) => ("la8", 2, 1),
        ImageRgb8(_) => ("rgb8", 3, 1),
        ImageRgba8(_) => ("rgba8", 4, 1),
        ImageLuma16(_) => ("l16", 2, 2),
        ImageLumaA16(_) => ("la16", 4, 2),
        ImageRgb16(_) => ("rgb16", 6, 2),
        ImageRgba16(_) => ("rgba16", 8, 2),
        ImageRgb32F(_) => ("rgb32f", 12, 4),
        ImageRgba32F(_) => ("rgba32f", 16, 4),
        _ => {
            return Err(anyhow!(JuizError::InvalidValueError {
                message: format!("this image format ({:?}) can not be sent in a frame", img.color())
            }))
        }
    })
}

fn bytes_per_pixel(format: &str) -> Option<u64> {
    Some(match format {
        "l8" => 1,
        "la8" => 2,
        "rgb8" => 3,
        "rgba8" => 4,
        "l16" => 2,
        "la16" => 4,
        "rgb16" => 6,
        "rgba16" => 8,
        "rgb32f" => 12,
        "rgba32f" => 16,
        _ => return None,
    })
}

/// 本体の説明から、本体の長さを求める。説明が正しくなければエラーの文
fn expected_body_len(desc: &BodyDesc) -> Result<u64, String> {
    match desc {
        BodyDesc::Image {
            width,
            height,
            format,
            stride,
            ..
        } => {
            let bpp = bytes_per_pixel(format)
                .ok_or_else(|| format!("unknown image format '{format}'"))?;
            let row = *width as u64 * bpp;
            if *stride < row {
                return Err(format!(
                    "stride ({stride}) must be width x bytes per pixel ({row}) or more"
                ));
            }
            stride
                .checked_mul(*height as u64)
                .ok_or_else(|| "image is too large".to_owned())
        }
        BodyDesc::Array { dtype, count, .. } => match dtype.as_str() {
            "i64le" | "f64le" => count
                .checked_mul(8)
                .ok_or_else(|| "array is too large".to_owned()),
            _ => Err(format!("unknown array dtype '{dtype}'")),
        },
    }
}

// ---- 書く側 ----

/// 送る本体。画像は書くときにカプセルをロックして画素を直接書く
enum OutBody {
    Image { capsule: CapsulePtr, len: u64 },
    Bytes(Vec<u8>),
    /// 共有メモリに書いてある本体 (B)。body_len は 0 で、バイトは続かない
    Shared,
}

impl OutBody {
    fn len(&self) -> u64 {
        match self {
            OutBody::Image { len, .. } => *len,
            OutBody::Bytes(b) => b.len() as u64,
            OutBody::Shared => 0,
        }
    }
}

/// カプセルを本体に出せるなら、その説明と本体を返す (画像と、要素の多い数の配列)。
/// Value は本体に出さなければ None、Empty なども None
fn body_of_capsule(
    capsule: &CapsulePtr,
    c: &Capsule,
) -> JuizResult<Option<(BodyDesc, OutBody)>> {
    if let Some(img) = c.try_as_image()? {
        let (format, bpp, channel_bytes) = image_format_of(img)?;
        let desc = BodyDesc::Image {
            width: img.width(),
            height: img.height(),
            format: format.to_owned(),
            stride: img.width() as u64 * bpp,
            shm: None,
        };
        let body = if cfg!(target_endian = "big") && channel_bytes > 1 {
            OutBody::Bytes(image_le_bytes(img, channel_bytes))
        } else {
            OutBody::Image {
                capsule: capsule.clone(),
                len: img.as_bytes().len() as u64,
            }
        };
        return Ok(Some((desc, body)));
    }
    if let Some(v) = c.try_as_value()? {
        if let Some((dtype, bytes)) = array_body(v) {
            let desc = BodyDesc::Array {
                dtype: dtype.to_owned(),
                count: (bytes.len() / 8) as u64,
                shm: None,
            };
            return Ok(Some((desc, OutBody::Bytes(bytes))));
        }
    }
    Ok(None)
}

/// 共有メモリ (B) に書く本体。Topic の送り手がリングの枠に書くのに使う
pub struct SharedBody {
    pub desc: BodyDesc,
    body: OutBody,
}

impl SharedBody {
    /// カプセルを本体に出せなければ (小さな Value、Empty など) None
    pub fn from_capsule(capsule: &CapsulePtr) -> JuizResult<Option<Self>> {
        let r = capsule.lock_as_capsule(|c| body_of_capsule(capsule, c))??;
        Ok(r.map(|(desc, body)| SharedBody { desc, body }))
    }

    pub fn len(&self) -> u64 {
        self.body.len()
    }

    /// 本体を dst (長さ len()) へ書く
    pub fn copy_into(&self, dst: &mut [u8]) -> JuizResult<()> {
        self.body.copy_into(dst)
    }

    /// 本体のバイト列を複製せずに f に渡す (画像はロックしたまま、broker-plugin-abi.md §16.11)。
    /// 共有メモリの本体には使えない
    pub fn with_bytes<R>(&self, f: impl FnOnce(&[u8]) -> R) -> JuizResult<R> {
        match &self.body {
            OutBody::Bytes(b) => Ok(f(b)),
            OutBody::Image { capsule, len } => capsule.lock_as_image(|img| {
                let bytes = img.as_bytes();
                if bytes.len() as u64 != *len {
                    return Err(anyhow!("the image was changed while it was being sent"));
                }
                Ok(f(bytes))
            })?,
            OutBody::Shared => Err(anyhow!("the body is in shared memory")),
        }
    }
}

impl OutBody {
    /// 本体を dst (長さ len()) へ書く。共有メモリの本体は何もしない
    fn copy_into(&self, dst: &mut [u8]) -> JuizResult<()> {
        match self {
            OutBody::Bytes(b) => {
                if dst.len() != b.len() {
                    return Err(anyhow!(
                        "the destination ({} bytes) does not match the body ({} bytes)",
                        dst.len(),
                        b.len()
                    ));
                }
                dst.copy_from_slice(b)
            }
            OutBody::Image { capsule, len } => capsule.lock_as_image(|img| -> JuizResult<()> {
                let bytes = img.as_bytes();
                if bytes.len() as u64 != *len || dst.len() != bytes.len() {
                    return Err(anyhow!("the image was changed while it was being sent"));
                }
                dst.copy_from_slice(bytes);
                Ok(())
            })??,
            OutBody::Shared => {}
        }
        Ok(())
    }
}

/// 組み立てたフレーム。`write_to` で書く
pub struct OutgoingFrame {
    header: FrameHeader,
    bodies: Vec<OutBody>,
}

/// 値が要素の多い数の配列なら、(dtype, 生バイト) にする。整数と小数が混ざっていれば JSON のまま (§3.4)
fn array_body(value: &Value) -> Option<(&'static str, Vec<u8>)> {
    let arr = value.as_array()?;
    if arr.len() < MIN_ARRAY_BODY_COUNT {
        return None;
    }
    if arr.iter().all(|v| v.as_i64().is_some()) {
        let mut bytes = Vec::with_capacity(arr.len() * 8);
        for v in arr.iter() {
            bytes.extend_from_slice(&v.as_i64().unwrap_or_default().to_le_bytes());
        }
        return Some(("i64le", bytes));
    }
    if arr.iter().all(|v| v.is_f64()) {
        let mut bytes = Vec::with_capacity(arr.len() * 8);
        for v in arr.iter() {
            bytes.extend_from_slice(&v.as_f64().unwrap_or_default().to_le_bytes());
        }
        return Some(("f64le", bytes));
    }
    None
}

/// 多バイトの画素をリトルエンディアンのバイト列にする (ビッグエンディアンの機械のときだけ使う)
fn image_le_bytes(img: &DynamicImage, channel_bytes: u64) -> Vec<u8> {
    let mut bytes = img.as_bytes().to_vec();
    if channel_bytes > 1 {
        for c in bytes.chunks_exact_mut(channel_bytes as usize) {
            c.reverse();
        }
    }
    bytes
}

impl OutgoingFrame {
    /// カプセルの表し方 (§3.3) とオプションを返す。本体に出すものは bodies に足す
    fn capsule_repr(
        &mut self,
        capsule: &CapsulePtr,
    ) -> JuizResult<(Value, HashMap<String, String>)> {
        let index = self.bodies.len();
        let (repr, options, body) = capsule.lock_as_capsule(
            |c| -> JuizResult<(Value, HashMap<String, String>, Option<(BodyDesc, OutBody)>)> {
                let options = c.get_options().clone();
                if c.is_empty() {
                    return Ok((jvalue!({"empty": true}), options, None));
                }
                if let Some((desc, body)) = body_of_capsule(capsule, c)? {
                    return Ok((jvalue!({"body": index}), options, Some((desc, body))));
                }
                if let Some(v) = c.try_as_value()? {
                    return Ok((jvalue!({"value": v}), options, None));
                }
                Err(anyhow!(JuizError::InvalidValueError {
                    message: format!("this capsule can not be sent in a frame ({c})")
                }))
            },
        )??;
        if let Some((desc, body)) = body {
            self.header.bodies.push(desc);
            self.bodies.push(body);
        }
        Ok((repr, options))
    }

    /// 要求のフレーム。param は CapsuleMap の param (method_name などを含む)
    pub fn request(id: u64, map: &CapsuleMap) -> JuizResult<Self> {
        let mut frame = OutgoingFrame {
            header: FrameHeader::new(id, FrameKind::Request),
            bodies: Vec::new(),
        };
        let mut m = Map::new();
        for (key, capsule) in map.iter() {
            let (repr, _options) = frame.capsule_repr(capsule)?;
            m.insert(key.clone(), repr);
        }
        frame.header.param = Some(map.get_params().clone());
        frame.header.map = Some(m);
        Ok(frame)
    }

    /// 応答のフレーム
    pub fn response(id: u64, result: &CapsulePtr) -> JuizResult<Self> {
        let mut frame = OutgoingFrame {
            header: FrameHeader::new(id, FrameKind::Response),
            bodies: Vec::new(),
        };
        let (repr, options) = frame.capsule_repr(result)?;
        frame.header.result = Some(repr);
        if !options.is_empty() {
            frame.header.option = Some(options);
        }
        Ok(frame)
    }

    /// 本体を共有メモリに置いた要求のフレーム (B、§6.4)。map は {arg_name: {"body": 0}} だけ
    pub fn shared_request(
        id: u64,
        param: HashMap<String, String>,
        arg_name: &str,
        desc: BodyDesc,
    ) -> Self {
        let mut header = FrameHeader::new(id, FrameKind::Request);
        let mut m = Map::new();
        m.insert(arg_name.to_owned(), jvalue!({"body": 0}));
        header.param = Some(param);
        header.map = Some(m);
        header.bodies.push(desc);
        OutgoingFrame {
            header,
            bodies: vec![OutBody::Shared],
        }
    }

    /// 本体の無い要求のフレーム (param だけ)
    pub fn param_request(id: u64, param: HashMap<String, String>) -> Self {
        let mut header = FrameHeader::new(id, FrameKind::Request);
        header.param = Some(param);
        OutgoingFrame {
            header,
            bodies: Vec::new(),
        }
    }

    /// write_to が書くバイト数 (先頭 4 + ヘッダの長さ 4 + ヘッダ + 本体ごとに長さ 8 と本体、§3.1)。
    /// ブローカーの C ABI で、送る前にプラグインへ長さを知らせるのに使う (docs/spec/broker-plugin-abi.md §5.2)
    pub fn encoded_len(&self) -> JuizResult<u64> {
        let mut len = 8 + serde_json::to_vec(&self.header)?.len() as u64;
        for body in self.bodies.iter() {
            len += 8 + body.len();
        }
        Ok(len)
    }

    /// フレームをバイト列にする (ファイル記述子と一緒に 1 度に送るときに使う)
    pub fn to_bytes(&self) -> JuizResult<Vec<u8>> {
        let mut buf = Vec::new();
        self.write_to(&mut buf)?;
        Ok(buf)
    }

    /// エラー応答のフレーム
    pub fn error(id: u64, class_name: &str, function_name: &str, message: String) -> Self {
        let mut header = FrameHeader::new(id, FrameKind::Error);
        header.error = Some(FrameError {
            class_name: class_name.to_owned(),
            function_name: function_name.to_owned(),
            message,
        });
        OutgoingFrame {
            header,
            bodies: Vec::new(),
        }
    }

    pub fn header(&self) -> &FrameHeader {
        &self.header
    }

    /// ヘッダを書き換える (Rust プラグインの C ABI で `{"native": <番号>}` を足すのに使う)
    pub fn header_mut(&mut self) -> &mut FrameHeader {
        &mut self.header
    }

    /// Rust プラグインの C ABI の引数のフレーム (docs/spec/rust-plugin-abi.md §5.1)。
    /// id は 0、param は CapsuleMap に param があるときだけ入れる
    pub fn call_request(map: &CapsuleMap) -> JuizResult<Self> {
        let mut frame = Self::request(0, map)?;
        if map.get_params().is_empty() {
            frame.header.param = None;
        }
        Ok(frame)
    }

    /// ヘッダの JSON (先頭の "JZF1" と長さは付けない。Rust プラグインの C ABI で使う)
    pub fn header_bytes(&self) -> JuizResult<Vec<u8>> {
        Ok(serde_json::to_vec(&self.header)?)
    }

    /// 本体の数
    pub fn body_count(&self) -> usize {
        self.bodies.len()
    }

    /// 本体 index のバイト数
    pub fn body_len(&self, index: usize) -> Option<u64> {
        self.bodies.get(index).map(|b| b.len())
    }

    /// 本体 index を dst (長さ body_len(index)) へ書く。画像は複製せずにカプセルから直接写す
    pub fn copy_body_into(&self, index: usize, dst: &mut [u8]) -> JuizResult<()> {
        self.bodies
            .get(index)
            .ok_or_else(|| anyhow!("body {index} is not in the frame"))?
            .copy_into(dst)
    }

    /// フレームを書く。小さな部分 (先頭、ヘッダ、本体の長さ) はまとめて書き、本体は複製せずに書く
    pub fn write_to<W: Write>(&self, w: &mut W) -> JuizResult<()> {
        let header = serde_json::to_vec(&self.header)?;
        let header_len: u32 = header
            .len()
            .try_into()
            .map_err(|_| anyhow!("frame header is too large ({} bytes)", header.len()))?;
        let mut small = Vec::with_capacity(header.len() + 16);
        small.extend_from_slice(&MAGIC);
        small.extend_from_slice(&header_len.to_le_bytes());
        small.extend_from_slice(&header);
        for body in self.bodies.iter() {
            match body {
                OutBody::Shared => {
                    small.extend_from_slice(&0u64.to_le_bytes());
                }
                OutBody::Bytes(bytes) => {
                    small.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                    if bytes.len() < 64 * 1024 {
                        small.extend_from_slice(bytes);
                    } else {
                        w.write_all(&small)?;
                        small.clear();
                        w.write_all(bytes)?;
                    }
                }
                OutBody::Image { capsule, len } => {
                    small.extend_from_slice(&len.to_le_bytes());
                    w.write_all(&small)?;
                    small.clear();
                    capsule.lock_as_image(|img| -> JuizResult<()> {
                        let bytes = img.as_bytes();
                        if bytes.len() as u64 != *len {
                            return Err(anyhow!(
                                "the image was changed while it was being sent"
                            ));
                        }
                        Ok(w.write_all(bytes)?)
                    })??;
                }
            }
        }
        if !small.is_empty() {
            w.write_all(&small)?;
        }
        w.flush()?;
        Ok(())
    }
}

// ---- 読む側 ----

/// 読むときの上限 (§3.5)
#[derive(Debug, Clone, Copy)]
pub struct FrameLimits {
    pub max_header_bytes: u64,
    pub max_frame_bytes: u64,
}

impl Default for FrameLimits {
    fn default() -> Self {
        FrameLimits {
            max_header_bytes: DEFAULT_MAX_HEADER_BYTES,
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
        }
    }
}

/// フレームを読めなかったとき、接続をどうするか
#[derive(Debug)]
pub enum FrameReadError {
    /// 相手がフレームの始まりで閉じた
    Closed,
    /// 区切りがわからなくなった (先頭が違う、途中で切れた、読み取りの失敗)。応答を返さずに閉じる
    Broken(anyhow::Error),
    /// エラー応答を返してから閉じる (ヘッダが長すぎる、ヘッダが読めない)
    Fatal { id: u64, error: anyhow::Error },
    /// 区切りは保てている。エラー応答を返し、接続は保つ
    Invalid { id: u64, error: anyhow::Error },
}

impl std::fmt::Display for FrameReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameReadError::Closed => f.write_str("connection closed"),
            FrameReadError::Broken(e) => write!(f, "broken frame: {e:#}"),
            FrameReadError::Fatal { error, .. } => write!(f, "invalid frame: {error:#}"),
            FrameReadError::Invalid { error, .. } => write!(f, "invalid frame: {error:#}"),
        }
    }
}

impl From<FrameReadError> for anyhow::Error {
    fn from(e: FrameReadError) -> Self {
        match e {
            FrameReadError::Broken(e) => e,
            FrameReadError::Fatal { error, .. } | FrameReadError::Invalid { error, .. } => error,
            FrameReadError::Closed => anyhow!("connection closed"),
        }
    }
}

/// 受け取った本体
#[derive(Debug)]
pub enum IncomingBody {
    Image(DynamicImage),
    Array(Value),
    /// 共有メモリにある本体 (B)。ブローカーが共有メモリから読んで置き換える
    Shared(BodyDesc),
}

/// 読んだフレーム
#[derive(Debug)]
pub struct IncomingFrame {
    pub header: FrameHeader,
    bodies: Vec<Option<IncomingBody>>,
    /// `{"native": <番号>}` で指す Native (Rust プラグインの C ABI、docs/spec/rust-plugin-abi.md §10)。
    /// フレームの外で渡され、[`IncomingFrame::set_natives`] で置く
    natives: Vec<Option<Capsule>>,
}

/// u8 / u16 / f32 / i64 / f64 の Vec。どのビット列も正しい値になる型だけに使う
trait PlainScalar: Copy + Default {
    fn swap_from_le(self) -> Self;

    /// 余白の無い count 個を、0 で埋めずに新しい領域へ読む (できる型だけ。できなければ None)。
    /// 大きな画像では、0 で埋めるだけで複製 1 回分の時間がかかる (#333)
    fn read_exact_vec<R: Read>(_r: &mut R, _count: usize) -> io::Result<Option<Vec<Self>>> {
        Ok(None)
    }
}
macro_rules! plain_scalar {
    ($($t:ty => $bits:ty),*) => {$(
        impl PlainScalar for $t {
            fn swap_from_le(self) -> Self {
                <$t>::from_bits(<$bits>::from_le(self.to_bits()))
            }
        }
    )*};
}
impl PlainScalar for u8 {
    fn swap_from_le(self) -> Self {
        self
    }

    fn read_exact_vec<R: Read>(r: &mut R, count: usize) -> io::Result<Option<Vec<u8>>> {
        let mut v = Vec::with_capacity(count);
        r.take(count as u64).read_to_end(&mut v)?;
        if v.len() != count {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "frame body is too short"));
        }
        Ok(Some(v))
    }
}
impl PlainScalar for u16 {
    fn swap_from_le(self) -> Self {
        u16::from_le(self)
    }
}
impl PlainScalar for i64 {
    fn swap_from_le(self) -> Self {
        i64::from_le(self)
    }
}
plain_scalar!(f32 => u32, f64 => u64);

fn as_mut_bytes<T: PlainScalar>(v: &mut [T]) -> &mut [u8] {
    // SAFETY: T は u8/u16/f32/i64/f64 だけで、パディングが無く、どのビット列も正しい値になる
    unsafe {
        std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, std::mem::size_of_val(v))
    }
}

/// 長さ count の Vec<T> に、行ごとに row_bytes を読み、stride との差を読み飛ばす
fn read_rows<T: PlainScalar, R: Read>(
    r: &mut R,
    count: usize,
    row_bytes: usize,
    stride: usize,
    rows: usize,
) -> io::Result<Vec<T>> {
    if stride == row_bytes && row_bytes * rows == count * std::mem::size_of::<T>() {
        if let Some(v) = T::read_exact_vec(r, count)? {
            return Ok(v);
        }
    }
    let mut v: Vec<T> = vec![T::default(); count];
    fill_rows(r, &mut v, row_bytes, stride, rows)?;
    Ok(v)
}

/// 用意した領域 v に、行ごとに row_bytes を読み、stride との差を読み飛ばす
fn fill_rows<T: PlainScalar, R: Read>(
    r: &mut R,
    v: &mut [T],
    row_bytes: usize,
    stride: usize,
    rows: usize,
) -> io::Result<()> {
    {
        let bytes = as_mut_bytes(v);
        if row_bytes == 0 {
            skip(r, (stride * rows) as u64)?;
        } else if stride == row_bytes {
            r.read_exact(bytes)?;
        } else {
            let mut pad = vec![0u8; stride - row_bytes];
            for row in bytes.chunks_exact_mut(row_bytes).take(rows) {
                r.read_exact(row)?;
                r.read_exact(&mut pad)?;
            }
        }
    }
    if cfg!(target_endian = "big") {
        for x in v.iter_mut() {
            *x = x.swap_from_le();
        }
    }
    Ok(())
}

fn read_image<R: Read>(
    r: &mut R,
    width: u32,
    height: u32,
    format: &str,
    stride: u64,
    spare: &mut Option<DynamicImage>,
) -> JuizResult<DynamicImage> {
    let bpp = bytes_per_pixel(format).ok_or_else(|| anyhow!("unknown image format '{format}'"))?;
    let row_bytes = (width as u64 * bpp) as usize;
    let stride = stride as usize;
    let rows = height as usize;
    let pixels = width as usize * rows;
    let size_err = || anyhow!("image size does not match ({width}x{height} {format})");
    // 同じ大きさ・形式の使い終わった画像があれば、その領域に読む (新しい領域のページフォールトを避ける)
    let reusable = spare
        .as_ref()
        .is_some_and(|img| img.width() == width && img.height() == height && image_format_of(img).is_ok_and(|f| f.0 == format));
    macro_rules! read_as {
        ($t:ty, $channels:expr, $variant:ident) => {{
            if reusable {
                let Some(DynamicImage::$variant(mut buf)) = spare.take() else {
                    unreachable!("the spare image was checked above")
                };
                fill_rows::<$t, R>(r, &mut buf, row_bytes, stride, rows)?;
                DynamicImage::$variant(buf)
            } else {
                let v = read_rows::<$t, R>(r, pixels * $channels, row_bytes, stride, rows)?;
                DynamicImage::$variant(ImageBuffer::from_raw(width, height, v).ok_or_else(size_err)?)
            }
        }};
    }
    Ok(match format {
        "l8" => read_as!(u8, 1, ImageLuma8),
        "la8" => read_as!(u8, 2, ImageLumaA8),
        "rgb8" => read_as!(u8, 3, ImageRgb8),
        "rgba8" => read_as!(u8, 4, ImageRgba8),
        "l16" => read_as!(u16, 1, ImageLuma16),
        "la16" => read_as!(u16, 2, ImageLumaA16),
        "rgb16" => read_as!(u16, 3, ImageRgb16),
        "rgba16" => read_as!(u16, 4, ImageRgba16),
        "rgb32f" => read_as!(f32, 3, ImageRgb32F),
        "rgba32f" => read_as!(f32, 4, ImageRgba32F),
        _ => return Err(anyhow!("unknown image format '{format}'")),
    })
}

fn read_array<R: Read>(r: &mut R, dtype: &str, count: u64) -> JuizResult<Value> {
    let count = count as usize;
    let values: Vec<Value> = match dtype {
        "i64le" => read_rows::<i64, R>(r, count, count * 8, count * 8, 1)?
            .into_iter()
            .map(|x| Value::Number(x.into()))
            .collect(),
        "f64le" => read_rows::<f64, R>(r, count, count * 8, count * 8, 1)?
            .into_iter()
            .map(|x| Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null))
            .collect(),
        _ => return Err(anyhow!("unknown array dtype '{dtype}'")),
    };
    Ok(Value::Array(values))
}

fn read_body<R: Read>(
    r: &mut R,
    desc: &BodyDesc,
    spare: &mut Option<DynamicImage>,
) -> JuizResult<IncomingBody> {
    match desc {
        BodyDesc::Image {
            width,
            height,
            format,
            stride,
            ..
        } => read_image(r, *width, *height, format, *stride, spare).map(IncomingBody::Image),
        BodyDesc::Array { dtype, count, .. } => {
            read_array(r, dtype, *count).map(IncomingBody::Array)
        }
    }
}

/// 共有メモリから写した本体のバイト列 (長さは説明どおり) をカプセルにする (B、§6.4)
pub fn capsule_from_body_bytes(desc: &BodyDesc, bytes: &[u8]) -> JuizResult<Capsule> {
    capsule_from_body_bytes_reusing(desc, bytes, &mut None)
}

/// capsule_from_body_bytes と同じ。spare が同じ大きさ・形式の画像なら、新しく確保せずにその領域へ写す
/// (使ったら spare は None になる。合わなければ spare には触らない)
pub fn capsule_from_body_bytes_reusing(
    desc: &BodyDesc,
    bytes: &[u8],
    spare: &mut Option<DynamicImage>,
) -> JuizResult<Capsule> {
    let expected = desc.body_len()?;
    if expected != bytes.len() as u64 {
        return Err(anyhow!(
            "body length {} does not match its description ({expected} bytes)",
            bytes.len()
        ));
    }
    Ok(match read_body(&mut &bytes[..], desc, spare)? {
        IncomingBody::Image(img) => Capsule::from(img),
        IncomingBody::Array(v) => Capsule::from(v),
        IncomingBody::Shared(_) => unreachable!("read_body never returns a shared body"),
    })
}

/// 先頭の 4 バイトを読む。何も読まずに閉じられたら None
fn read_magic<R: Read>(r: &mut R) -> io::Result<Option<[u8; 4]>> {
    let mut buf = [0u8; 4];
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(Some(buf))
}

fn read_u32<R: Read>(r: &mut R) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64<R: Read>(r: &mut R) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn skip<R: Read>(r: &mut R, len: u64) -> io::Result<()> {
    let skipped = io::copy(&mut r.take(len), &mut io::sink())?;
    if skipped != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

/// ヘッダの JSON から id だけでも取り出す (エラー応答に使う)
fn id_of(header: &[u8]) -> u64 {
    serde_json::from_slice::<Value>(header)
        .ok()
        .and_then(|v| v.get("id").and_then(|id| id.as_u64()))
        .unwrap_or(0)
}

/// フレームを 1 つ読む
pub fn read_frame<R: Read>(r: &mut R, limits: &FrameLimits) -> Result<IncomingFrame, FrameReadError> {
    let broken = |e: io::Error| FrameReadError::Broken(anyhow!(e));
    let magic = match read_magic(r).map_err(broken)? {
        None => return Err(FrameReadError::Closed),
        Some(m) => m,
    };
    if magic != MAGIC {
        return Err(FrameReadError::Broken(anyhow!(
            "this is not a juiz frame (the first 4 bytes are {magic:?}, expected \"JZF1\")"
        )));
    }
    let header_len = read_u32(r).map_err(broken)? as u64;
    if header_len > limits.max_header_bytes {
        return Err(FrameReadError::Fatal {
            id: 0,
            error: anyhow!(
                "frame header is too large ({header_len} bytes > {} bytes)",
                limits.max_header_bytes
            ),
        });
    }
    let mut header_bytes = vec![0u8; header_len as usize];
    r.read_exact(&mut header_bytes).map_err(broken)?;
    let header: FrameHeader = serde_json::from_slice(&header_bytes).map_err(|e| {
        FrameReadError::Fatal {
            id: id_of(&header_bytes),
            error: anyhow!("can not read the frame header ({e})"),
        }
    })?;
    let id = header.id;

    // 本体は説明と長さを確かめてから読む。合わないものは長さだけ読み飛ばして区切りを保つ
    let mut total = 8 + header_len;
    let mut bodies = Vec::with_capacity(header.bodies.len());
    let mut first_error: Option<anyhow::Error> = None;
    for (i, desc) in header.bodies.iter().enumerate() {
        let body_len = read_u64(r).map_err(broken)?;
        total = total.saturating_add(8).saturating_add(body_len);
        let problem = if first_error.is_some() {
            Some(None)
        } else if total > limits.max_frame_bytes {
            Some(Some(anyhow!(
                "frame is too large (more than {} bytes)",
                limits.max_frame_bytes
            )))
        } else if let Some(shm) = desc.shm() {
            match expected_body_len(desc) {
                Err(msg) => Some(Some(anyhow!("body {i}: {msg}"))),
                Ok(_) if body_len != 0 => Some(Some(anyhow!(
                    "body {i}: a body in shared memory must have body_len 0 ({body_len})"
                ))),
                Ok(expected) if expected != shm.len => Some(Some(anyhow!(
                    "body {i}: shared memory length {} does not match its description ({expected} bytes)",
                    shm.len
                ))),
                Ok(_) => None,
            }
        } else {
            match expected_body_len(desc) {
                Err(msg) => Some(Some(anyhow!("body {i}: {msg}"))),
                Ok(expected) if expected != body_len => Some(Some(anyhow!(
                    "body {i}: length {body_len} does not match its description ({expected} bytes)"
                ))),
                Ok(_) => None,
            }
        };
        match problem {
            Some(err) => {
                if let Some(err) = err {
                    first_error = Some(err);
                }
                skip(r, body_len).map_err(broken)?;
                bodies.push(None);
            }
            None if desc.shm().is_some() => bodies.push(Some(IncomingBody::Shared(desc.clone()))),
            None => {
                let body = read_body(r, desc, &mut None);
                // 長さは確かめてあるので、ここで失敗するのは読み取りの失敗だけ
                bodies.push(Some(body.map_err(FrameReadError::Broken)?));
            }
        }
    }
    if let Some(error) = first_error {
        return Err(FrameReadError::Invalid { id, error });
    }
    Ok(IncomingFrame {
        header,
        bodies,
        natives: Vec::new(),
    })
}

/// メモリ上で受け渡す本体の説明を確かめ、本体の長さを返す (Rust プラグインの C ABI、§5.1)。
/// 共有メモリ (shm) の本体と、行の終わりに余白のある画像 (stride) はエラー
fn check_part_desc(i: usize, desc: &BodyDesc) -> JuizResult<u64> {
    if desc.shm().is_some() {
        return Err(anyhow!("body {i}: a body in shared memory can not be used here"));
    }
    if let BodyDesc::Image {
        width,
        format,
        stride,
        ..
    } = desc
    {
        let row = bytes_per_pixel(format)
            .map(|bpp| *width as u64 * bpp)
            .ok_or_else(|| anyhow!("body {i}: unknown image format '{format}'"))?;
        if *stride != row {
            return Err(anyhow!(
                "body {i}: stride ({stride}) must be width x bytes per pixel ({row}) without padding"
            ));
        }
    }
    expected_body_len(desc).map_err(|m| anyhow!("body {i}: {m}"))
}

/// メモリ上のヘッダ (先頭の "JZF1" と長さの無い JSON) と本体からフレームを読む
/// (Rust プラグインの C ABI、docs/spec/rust-plugin-abi.md §5.1)。
///
/// IPC・qmp のフレームと違い、共有メモリ (shm) の本体と、行の終わりに余白のある画像 (stride) はエラーにする。
/// 本体は説明どおりの長さでなければならない。本体はここで最終的な領域に 1 回だけ写す。
pub fn read_frame_parts(
    header: &[u8],
    bodies: &[&[u8]],
    limits: &FrameLimits,
) -> JuizResult<IncomingFrame> {
    read_frame_parts_reusing(header, bodies, limits, &mut Vec::new())
}

/// read_frame_parts と同じ。画像の本体は、spares の中に同じ大きさ・形式の画像があれば、その領域に読む
/// (使ったものは spares から取り除く。新しい領域のページフォールトを避ける、issue #339)
pub fn read_frame_parts_reusing(
    header: &[u8],
    bodies: &[&[u8]],
    limits: &FrameLimits,
    spares: &mut Vec<DynamicImage>,
) -> JuizResult<IncomingFrame> {
    if header.len() as u64 > limits.max_header_bytes {
        return Err(anyhow!(
            "frame header is too large ({} bytes > {} bytes)",
            header.len(),
            limits.max_header_bytes
        ));
    }
    let header: FrameHeader = serde_json::from_slice(header)
        .map_err(|e| anyhow!("can not read the frame header ({e})"))?;
    if header.bodies.len() != bodies.len() {
        return Err(anyhow!(
            "the header describes {} bodies, but {} bodies are given",
            header.bodies.len(),
            bodies.len()
        ));
    }
    let mut total = header.bodies.len() as u64;
    let mut incoming = Vec::with_capacity(bodies.len());
    for (i, (desc, bytes)) in header.bodies.iter().zip(bodies.iter()).enumerate() {
        let expected = check_part_desc(i, desc)?;
        if expected != bytes.len() as u64 {
            return Err(anyhow!(
                "body {i}: length {} does not match its description ({expected} bytes)",
                bytes.len()
            ));
        }
        total = total.saturating_add(bytes.len() as u64);
        if total > limits.max_frame_bytes {
            return Err(anyhow!(
                "frame is too large (more than {} bytes)",
                limits.max_frame_bytes
            ));
        }
        let mut spare = match desc {
            BodyDesc::Image {
                width,
                height,
                format,
                ..
            } => spares
                .iter()
                .position(|img| {
                    img.width() == *width
                        && img.height() == *height
                        && image_format_of(img).is_ok_and(|f| f.0 == format)
                })
                .map(|i| spares.swap_remove(i)),
            _ => None,
        };
        let body = read_body(&mut &bytes[..], desc, &mut spare);
        if let Some(img) = spare {
            spares.push(img);
        }
        incoming.push(Some(body?));
    }
    Ok(IncomingFrame {
        header,
        bodies: incoming,
        natives: Vec::new(),
    })
}

impl IncomingFrame {
    pub fn id(&self) -> u64 {
        self.header.id
    }

    pub fn kind(&self) -> FrameKind {
        self.header.kind
    }

    /// `{"native": <番号>}` で指す Native を置く (Rust プラグインの C ABI、docs/spec/rust-plugin-abi.md §10)。
    /// 番号は natives の添字。置かずに `{"native": …}` を読むとエラー
    pub fn set_natives(&mut self, natives: Vec<Capsule>) {
        self.natives = natives.into_iter().map(Some).collect();
    }

    /// 本体を取り出す (同じ本体を 2 度は使えない)
    pub fn take_body(&mut self, index: usize) -> Option<IncomingBody> {
        self.bodies.get_mut(index).and_then(|b| b.take())
    }

    /// 共有メモリにある本体があるか (B)
    pub fn has_shared_body(&self) -> bool {
        self.bodies
            .iter()
            .any(|b| matches!(b, Some(IncomingBody::Shared(_))))
    }

    /// カプセルの表し方からカプセルを作る。本体は取り出す (同じ本体を 2 度は使えない)
    fn capsule_from_repr(&mut self, repr: Value) -> JuizResult<Capsule> {
        let invalid = |repr: &Value| {
            anyhow!(JuizError::InvalidValueError {
                message: format!("invalid capsule in frame ({repr})")
            })
        };
        let Value::Object(mut obj) = repr else {
            return Err(invalid(&repr));
        };
        if let Some(v) = obj.remove("value") {
            return Ok(Capsule::from(v));
        }
        if obj.get("empty").and_then(|v| v.as_bool()) == Some(true) {
            return Ok(Capsule::empty());
        }
        if let Some(index) = obj.get("native").and_then(|v| v.as_u64()) {
            return self
                .natives
                .get_mut(index as usize)
                .and_then(|n| n.take())
                .ok_or_else(|| anyhow!("native {index} is not in the frame"));
        }
        if let Some(index) = obj.get("body").and_then(|v| v.as_u64()) {
            let body = self
                .bodies
                .get_mut(index as usize)
                .and_then(|b| b.take())
                .ok_or_else(|| anyhow!("body {index} is not in the frame"))?;
            return Ok(match body {
                IncomingBody::Image(img) => Capsule::from(img),
                IncomingBody::Array(v) => Capsule::from(v),
                IncomingBody::Shared(_) => {
                    return Err(anyhow!(
                        "body {index} is in shared memory, but this request can not use it"
                    ))
                }
            });
        }
        Err(invalid(&Value::Object(obj)))
    }

    /// 要求のフレームを CapsuleMap にする。param が無ければエラー
    pub fn into_capsule_map(self) -> JuizResult<CapsuleMap> {
        self.into_capsule_map_inner(true)
    }

    /// 要求のフレームを CapsuleMap にする。param は無くてよい (Rust プラグインの C ABI、§5.1)
    pub fn into_call_map(self) -> JuizResult<CapsuleMap> {
        self.into_capsule_map_inner(false)
    }

    fn into_capsule_map_inner(mut self, param_required: bool) -> JuizResult<CapsuleMap> {
        if self.header.kind != FrameKind::Request {
            return Err(anyhow!("frame is not a request ({:?})", self.header.kind));
        }
        let param = match self.header.param.take() {
            Some(p) => p,
            None if param_required => return Err(anyhow!("request frame has no 'param'")),
            None => HashMap::new(),
        };
        let mut cm = CapsuleMap::new();
        for (k, v) in param.iter() {
            cm.set_param(k, v);
        }
        if let Some(map) = self.header.map.take() {
            for (k, repr) in map {
                let c = self.capsule_from_repr(repr)?;
                cm.insert(k, c.into());
            }
        }
        Ok(cm)
    }

    /// 応答のフレームをカプセルにする。エラー応答は BrokerProxyRemoteError にする
    pub fn into_capsule_ptr(self) -> JuizResult<CapsulePtr> {
        self.into_capsule().map(Into::into)
    }

    /// 応答のフレームを Capsule にする (into_capsule_ptr と同じ。CapsulePtr に包まない)
    pub fn into_capsule(mut self) -> JuizResult<Capsule> {
        match self.header.kind {
            FrameKind::Response => {
                let repr = self
                    .header
                    .result
                    .take()
                    .ok_or_else(|| anyhow!("response frame has no 'result'"))?;
                let mut c = self.capsule_from_repr(repr)?;
                if let Some(option) = self.header.option.take() {
                    for (k, v) in option.iter() {
                        c.set_option(k, v);
                    }
                }
                Ok(c)
            }
            FrameKind::Error => {
                let e = self.header.error.take().unwrap_or_default();
                Err(anyhow!(JuizError::BrokerProxyRemoteError {
                    class_name: e.class_name,
                    function_name: e.function_name,
                    message: e.message,
                }))
            }
            FrameKind::Request => Err(anyhow!("expected a response, but got a request frame")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Luma, Rgb, Rgba};

    fn roundtrip_request(map: CapsuleMap) -> CapsuleMap {
        let mut buf = Vec::new();
        OutgoingFrame::request(3, &map).unwrap().write_to(&mut buf).unwrap();
        let frame = read_frame(&mut buf.as_slice(), &FrameLimits::default()).unwrap();
        assert_eq!(frame.id(), 3);
        frame.into_capsule_map().unwrap()
    }

    fn roundtrip_response(c: CapsulePtr) -> CapsulePtr {
        let mut buf = Vec::new();
        OutgoingFrame::response(9, &c).unwrap().write_to(&mut buf).unwrap();
        let frame = read_frame(&mut buf.as_slice(), &FrameLimits::default()).unwrap();
        assert_eq!(frame.id(), 9);
        frame.into_capsule_ptr().unwrap()
    }

    fn images() -> Vec<DynamicImage> {
        let (w, h) = (7u32, 5u32);
        vec![
            DynamicImage::ImageLuma8(ImageBuffer::from_fn(w, h, |x, y| Luma([(x * 10 + y) as u8]))),
            DynamicImage::ImageRgb8(ImageBuffer::from_fn(w, h, |x, y| {
                Rgb([x as u8, y as u8, (x * y) as u8])
            })),
            DynamicImage::ImageRgba8(ImageBuffer::from_fn(w, h, |x, y| {
                Rgba([x as u8, y as u8, 3, 255])
            })),
            DynamicImage::ImageLuma16(ImageBuffer::from_fn(w, h, |x, y| {
                Luma([(x * 1000 + y * 7) as u16])
            })),
            DynamicImage::ImageRgba32F(ImageBuffer::from_fn(w, h, |x, y| {
                Rgba([x as f32 * 0.5, y as f32 * -1.25, 3.0, 1.0])
            })),
        ]
    }

    #[test]
    fn request_keeps_values_images_and_params() {
        let mut map = CapsuleMap::new();
        map.set_param("method_name", "update");
        map.set_param("class_name", "process");
        map.insert("gain".to_owned(), jvalue!(1.5).into());
        map.insert("count".to_owned(), jvalue!(3).into());
        map.insert("obj".to_owned(), jvalue!({"a": [1, 2.5, "x"]}).into());
        for (i, img) in images().into_iter().enumerate() {
            map.insert(format!("img{i}"), img.into());
        }
        let got = roundtrip_request(map);
        assert_eq!(got.get_param("method_name").unwrap(), "update");
        assert_eq!(got.get_param("class_name").unwrap(), "process");
        assert_eq!(got.get("gain").unwrap().extract_value().unwrap(), jvalue!(1.5));
        let count = got.get("count").unwrap().extract_value().unwrap();
        assert!(count.is_i64(), "integers stay integers ({count})");
        assert_eq!(
            got.get("obj").unwrap().extract_value().unwrap(),
            jvalue!({"a": [1, 2.5, "x"]})
        );
        for (i, img) in images().into_iter().enumerate() {
            let received = got.get(&format!("img{i}")).unwrap().extract_image().unwrap();
            assert_eq!(received, img, "image {i} ({:?})", img.color());
        }
    }

    #[test]
    fn response_keeps_image_and_options() {
        let mut c: CapsulePtr = images().remove(1).into();
        c.set_function_name("call").unwrap();
        c.set_class_name("process").unwrap();
        let got = roundtrip_response(c);
        assert_eq!(got.get_function_name().unwrap(), "call");
        assert_eq!(got.get_class_name().unwrap(), "process");
        assert_eq!(got.extract_image().unwrap(), images().remove(1));
    }

    #[test]
    fn empty_capsule_is_sent() {
        assert!(roundtrip_response(CapsulePtr::new()).is_empty().unwrap());
    }

    #[test]
    fn large_numeric_arrays_are_sent_as_bodies() {
        let ints: Vec<i64> = (0..3000).map(|i| i * 3 - 1000).collect();
        let floats: Vec<f64> = (0..2000).map(|i| i as f64 * 0.25).collect();
        let mut mixed: Vec<Value> = (0..2000).map(|i| jvalue!(i)).collect();
        mixed.push(jvalue!(0.5));

        let mut map = CapsuleMap::new();
        map.set_param("method_name", "update");
        map.insert("ints".to_owned(), jvalue!(ints).into());
        map.insert("floats".to_owned(), jvalue!(floats).into());
        map.insert("mixed".to_owned(), jvalue!(mixed).into());
        let frame = OutgoingFrame::request(1, &map).unwrap();
        // 整数だけと小数だけの配列は本体になり、混ざった配列は JSON のまま
        let mut dtypes: Vec<String> = frame
            .header()
            .bodies
            .iter()
            .map(|b| match b {
                BodyDesc::Array { dtype, .. } => dtype.clone(),
                _ => panic!(),
            })
            .collect();
        dtypes.sort();
        assert_eq!(dtypes, vec!["f64le", "i64le"]);

        let got = roundtrip_request(map);
        let ints_v = got.get("ints").unwrap().extract_value().unwrap();
        assert!(ints_v.as_array().unwrap().iter().all(|v| v.is_i64()));
        assert_eq!(ints_v, jvalue!(ints));
        let floats_v = got.get("floats").unwrap().extract_value().unwrap();
        assert!(floats_v.as_array().unwrap().iter().all(|v| v.is_f64()));
        assert_eq!(floats_v, jvalue!(floats));
        assert_eq!(got.get("mixed").unwrap().extract_value().unwrap(), jvalue!(mixed));
    }

    /// read_frame_parts_reusing は、合う画像だけを spares から取り、その領域に読む (#339)
    #[test]
    fn read_frame_parts_reusing_takes_matching_spares() {
        let img = DynamicImage::ImageRgb8(ImageBuffer::from_fn(6, 3, |x, y| image::Rgb([x as u8, y as u8, 5])));
        let c: CapsulePtr = Capsule::from(img.clone()).into();
        let frame = OutgoingFrame::response(0, &c).unwrap();
        let header = frame.header_bytes().unwrap();
        let mut body = vec![0u8; frame.body_len(0).unwrap() as usize];
        frame.copy_body_into(0, &mut body).unwrap();
        let blank = DynamicImage::new_rgb8(6, 3);
        let ptr = blank.as_bytes().as_ptr();
        let other = DynamicImage::new_rgb8(3, 6);
        let mut spares = vec![other.clone(), blank];
        let got = read_frame_parts_reusing(&header, &[&body], &FrameLimits::default(), &mut spares)
            .unwrap()
            .into_capsule_ptr()
            .unwrap()
            .extract_image()
            .unwrap();
        assert_eq!(got, img);
        assert_eq!(got.as_bytes().as_ptr(), ptr);
        assert_eq!(spares, vec![other]);
    }

    #[test]
    fn spare_image_is_reused_when_it_matches() {
        for img in images() {
            let (format, bpp, _) = image_format_of(&img).unwrap();
            let desc = BodyDesc::Image {
                width: img.width(),
                height: img.height(),
                format: format.to_owned(),
                stride: img.width() as u64 * bpp,
                shm: None,
            };
            // 同じ大きさ・形式なら、その領域に写して spare は空になる
            let blank = DynamicImage::new(img.width(), img.height(), img.color());
            let ptr = blank.as_bytes().as_ptr();
            let mut spare = Some(blank);
            let got = capsule_from_body_bytes_reusing(&desc, img.as_bytes(), &mut spare)
                .unwrap()
                .to_image()
                .unwrap();
            assert_eq!(got, img, "{format}");
            assert_eq!(got.as_bytes().as_ptr(), ptr, "{format}: the spare buffer is used");
            assert!(spare.is_none());

            // 大きさか形式が違えば、新しく確保して spare には触らない
            for other in [
                DynamicImage::new(img.width() + 1, img.height(), img.color()),
                DynamicImage::new(img.width(), img.height(), if format == "rgb8" {
                    image::ColorType::Rgba8
                } else {
                    image::ColorType::Rgb8
                }),
            ] {
                let mut spare = Some(other.clone());
                let got = capsule_from_body_bytes_reusing(&desc, img.as_bytes(), &mut spare)
                    .unwrap()
                    .to_image()
                    .unwrap();
                assert_eq!(got, img, "{format}");
                assert_eq!(spare, Some(other));
            }
        }
    }

    #[test]
    fn padded_stride_is_removed() {
        // 行の終わりに 2 バイトの余白がある 3x2 の rgb8
        let header = jvalue!({
            "id": 5, "kind": "response", "result": {"body": 0},
            "bodies": [{"kind": "image", "width": 3, "height": 2, "format": "rgb8", "stride": 11}]
        });
        let header = serde_json::to_vec(&header).unwrap();
        let mut buf = Vec::new();
        buf.extend_from_slice(&MAGIC);
        buf.extend_from_slice(&(header.len() as u32).to_le_bytes());
        buf.extend_from_slice(&header);
        buf.extend_from_slice(&22u64.to_le_bytes());
        for row in 0..2u8 {
            buf.extend((0..9u8).map(|i| row * 100 + i));
            buf.extend_from_slice(&[0xEE, 0xEE]);
        }
        let img = read_frame(&mut buf.as_slice(), &FrameLimits::default())
            .unwrap()
            .into_capsule_ptr()
            .unwrap()
            .extract_image()
            .unwrap();
        let mut expected: Vec<u8> = (0..9).collect();
        expected.extend((0..9).map(|i| 100 + i));
        assert_eq!(img.as_bytes(), expected.as_slice());
    }

    #[test]
    fn error_frame_becomes_remote_error() {
        let mut buf = Vec::new();
        OutgoingFrame::error(4, "process", "call", "boom".to_owned())
            .write_to(&mut buf)
            .unwrap();
        let e = read_frame(&mut buf.as_slice(), &FrameLimits::default())
            .unwrap()
            .into_capsule_ptr()
            .unwrap_err();
        match e.downcast_ref::<JuizError>() {
            Some(JuizError::BrokerProxyRemoteError {
                class_name,
                function_name,
                message,
            }) => {
                assert_eq!((class_name.as_str(), function_name.as_str()), ("process", "call"));
                assert_eq!(message, "boom");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn bad_frames() {
        let limits = FrameLimits::default();
        // 何も無ければ閉じられた
        assert!(matches!(read_frame(&mut &b""[..], &limits), Err(FrameReadError::Closed)));
        // 先頭が違う
        assert!(matches!(
            read_frame(&mut &b"HTTP/1.1"[..], &limits),
            Err(FrameReadError::Broken(_))
        ));
        // ヘッダが長すぎる
        let mut buf = MAGIC.to_vec();
        buf.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            read_frame(&mut buf.as_slice(), &limits),
            Err(FrameReadError::Fatal { .. })
        ));
        // ヘッダが JSON でない
        let mut buf = MAGIC.to_vec();
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(b"{{{");
        assert!(matches!(
            read_frame(&mut buf.as_slice(), &limits),
            Err(FrameReadError::Fatal { .. })
        ));
    }

    #[test]
    fn truncated_image_body_is_an_error() {
        // 0 で埋めずに読む (read_exact_vec) 経路でも、本体が足りなければエラーになる
        let c: CapsulePtr = Capsule::from(images()[1].clone()).into();
        let mut buf = Vec::new();
        OutgoingFrame::response(1, &c).unwrap().write_to(&mut buf).unwrap();
        buf.truncate(buf.len() - 1);
        assert!(read_frame(&mut buf.as_slice(), &FrameLimits::default()).is_err());
    }

    #[test]
    fn invalid_body_is_skipped_and_next_frame_is_readable() {
        // 説明と長さが合わない本体の後ろに、正しいフレームが続く
        let header = serde_json::to_vec(&jvalue!({
            "id": 8, "kind": "request", "param": {}, "map": {"img": {"body": 0}},
            "bodies": [{"kind": "image", "width": 4, "height": 4, "format": "rgb8", "stride": 12}]
        }))
        .unwrap();
        let mut buf = MAGIC.to_vec();
        buf.extend_from_slice(&(header.len() as u32).to_le_bytes());
        buf.extend_from_slice(&header);
        buf.extend_from_slice(&5u64.to_le_bytes());
        buf.extend_from_slice(&[1, 2, 3, 4, 5]);
        let mut map = CapsuleMap::new();
        map.set_param("method_name", "read");
        OutgoingFrame::request(9, &map).unwrap().write_to(&mut buf).unwrap();

        let mut r = buf.as_slice();
        match read_frame(&mut r, &FrameLimits::default()) {
            Err(FrameReadError::Invalid { id, .. }) => assert_eq!(id, 8),
            other => panic!("{other:?}"),
        }
        assert_eq!(read_frame(&mut r, &FrameLimits::default()).unwrap().id(), 9);

        // 合計の上限を超える本体も読み飛ばす
        let mut big = CapsuleMap::new();
        big.set_param("method_name", "update");
        big.insert("img".to_owned(), images().remove(1).into());
        let mut buf = Vec::new();
        OutgoingFrame::request(10, &big).unwrap().write_to(&mut buf).unwrap();
        OutgoingFrame::request(11, &map).unwrap().write_to(&mut buf).unwrap();
        let small = FrameLimits {
            max_header_bytes: DEFAULT_MAX_HEADER_BYTES,
            max_frame_bytes: 200,
        };
        let mut r = buf.as_slice();
        assert!(matches!(
            read_frame(&mut r, &small),
            Err(FrameReadError::Invalid { id: 10, .. })
        ));
        assert_eq!(read_frame(&mut r, &small).unwrap().id(), 11);
    }

    /// ヘッダの `trace` (docs/spec/telemetry.md §7.3)。無ければ出さず、古いヘッダ・知らない中のキーも読める
    #[test]
    fn trace_key_in_the_header() {
        let mut map = CapsuleMap::new();
        map.set_param("method_name", "update");

        // 付けなければヘッダに出ない
        let frame = OutgoingFrame::request(1, &map).unwrap();
        let json: Value = serde_json::from_slice(&frame.header_bytes().unwrap()).unwrap();
        assert!(json.get("trace").is_none());

        // 付けたら読める。tracestate が無ければ出さない
        let mut frame = OutgoingFrame::request(2, &map).unwrap();
        let trace = FrameTrace {
            traceparent: "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".to_owned(),
            tracestate: None,
        };
        frame.header_mut().trace = Some(trace.clone());
        let json: Value = serde_json::from_slice(&frame.header_bytes().unwrap()).unwrap();
        assert_eq!(
            json["trace"],
            jvalue!({"traceparent": "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"})
        );
        let mut buf = Vec::new();
        frame.write_to(&mut buf).unwrap();
        let got = read_frame(&mut buf.as_slice(), &FrameLimits::default()).unwrap();
        assert_eq!(got.header.trace, Some(trace));
        // trace は param・map に混ざらない
        let cm = got.into_capsule_map().unwrap();
        assert!(cm.get_param("trace").is_none());
        assert!(cm.get("trace").is_err());

        // 古いヘッダ (trace 無し) と、知らない中のキー
        let old: FrameHeader =
            serde_json::from_str(r#"{"id": 3, "kind": "request", "param": {"method_name": "read"}}"#).unwrap();
        assert_eq!(old.trace, None);
        let newer: FrameHeader = serde_json::from_str(
            r#"{"id": 4, "kind": "request",
                "trace": {"traceparent": "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
                          "tracestate": "a=b", "baggage": "k=v"}}"#,
        )
        .unwrap();
        assert_eq!(newer.trace.unwrap().tracestate.as_deref(), Some("a=b"));
    }
}
