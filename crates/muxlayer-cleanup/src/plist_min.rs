//! Minimal, defensive property-list reader (XML plist and binary bplist00).
//!
//! Only the subset needed to read `Info.plist`, container metadata and
//! launchd plists is supported: dictionaries, arrays, strings, integers,
//! reals, booleans, data, dates and UIDs. The parser is bounds-checked and
//! never executes or resolves external entities.

use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum PlValue {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    String(String),
    Data(Vec<u8>),
    Date(f64),
    Uid(u64),
    Array(Vec<PlValue>),
    Dict(BTreeMap<String, PlValue>),
}

impl PlValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            PlValue::String(s) => Some(s.as_str()),
            _ => None,
        }
    }
    pub fn as_dict(&self) -> Option<&BTreeMap<String, PlValue>> {
        match self {
            PlValue::Dict(d) => Some(d),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[PlValue]> {
        match self {
            PlValue::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            PlValue::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            PlValue::Int(v) => Some(*v),
            _ => None,
        }
    }
    pub fn get(&self, key: &str) -> Option<&PlValue> {
        self.as_dict().and_then(|d| d.get(key))
    }
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(|v| v.as_str())
    }
    pub fn get_strings(&self, key: &str) -> Vec<String> {
        match self.get(key) {
            Some(PlValue::Array(items)) => items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect(),
            Some(PlValue::String(s)) => vec![s.clone()],
            _ => Vec::new(),
        }
    }
}

const MAX_PLIST_BYTES: u64 = 8 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlistError(pub String);

impl std::fmt::Display for PlistError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for PlistError {}

/// Read a plist file with a size guard (never reads unbounded files).
pub fn read_plist(path: &Path) -> Result<PlValue, PlistError> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| PlistError(e.to_string()))?;
    if !meta.is_file() {
        return Err(PlistError("不是普通文件".to_string()));
    }
    if meta.len() > MAX_PLIST_BYTES {
        return Err(PlistError("plist 文件过大".to_string()));
    }
    let bytes = std::fs::read(path).map_err(|e| PlistError(e.to_string()))?;
    parse_plist(&bytes)
}

pub fn parse_plist(bytes: &[u8]) -> Result<PlValue, PlistError> {
    if bytes.starts_with(b"bplist00") {
        return parse_binary(bytes);
    }
    let head = &bytes[..bytes.len().min(1024)];
    let text = String::from_utf8_lossy(head);
    if text.contains("<plist")
        || text.trim_start().starts_with("<?xml")
        || text.contains("<!DOCTYPE plist")
    {
        return parse_xml(&String::from_utf8_lossy(bytes));
    }
    Err(PlistError("未知的 plist 格式".to_string()))
}

// ---------------------------------------------------------------------------
// XML plist
// ---------------------------------------------------------------------------

struct XmlParser<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
}

impl<'a> XmlParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            depth: 0,
        }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_misc(&mut self) {
        loop {
            let rest = self.rest();
            let trimmed = rest.trim_start();
            self.pos += rest.len() - trimmed.len();
            if trimmed.starts_with("<!--") {
                if let Some(end) = trimmed.find("-->") {
                    self.pos += end + 3;
                    continue;
                }
                self.pos = self.src.len();
                return;
            }
            if trimmed.starts_with("<?") {
                if let Some(end) = trimmed.find("?>") {
                    self.pos += end + 2;
                    continue;
                }
                self.pos = self.src.len();
                return;
            }
            if trimmed.starts_with("<!DOCTYPE") {
                if let Some(end) = trimmed.find('>') {
                    self.pos += end + 1;
                    continue;
                }
                self.pos = self.src.len();
                return;
            }
            return;
        }
    }

    fn read_tag(&mut self) -> Result<(String, bool, bool), PlistError> {
        // returns (name, is_closing, self_closing)
        self.skip_misc();
        let rest = self.rest();
        if !rest.starts_with('<') {
            return Err(PlistError(format!("期望标签，位置 {}", self.pos)));
        }
        let end = rest
            .find('>')
            .ok_or_else(|| PlistError("标签未闭合".to_string()))?;
        let inner = &rest[1..end];
        self.pos += end + 1;
        if let Some(close) = inner.strip_prefix('/') {
            return Ok((close.trim().to_string(), true, false));
        }
        let self_closing = inner.trim_end().ends_with('/');
        let body = inner.trim_end().trim_end_matches('/');
        let name = body.split_whitespace().next().unwrap_or("").to_string();
        Ok((name, false, self_closing))
    }

    fn read_text_until_close(&mut self, tag: &str) -> Result<String, PlistError> {
        let close = format!("</{tag}>");
        let rest = self.rest();
        let idx = rest
            .find(&close)
            .ok_or_else(|| PlistError(format!("缺少结束标签 {close}")))?;
        let raw = &rest[..idx];
        self.pos += idx + close.len();
        decode_entities(raw)
    }

    fn read_value(&mut self) -> Result<PlValue, PlistError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(PlistError("plist 嵌套过深".to_string()));
        }
        let result = self.read_value_inner();
        self.depth -= 1;
        result
    }

    fn read_value_inner(&mut self) -> Result<PlValue, PlistError> {
        let (tag, closing, self_closing) = self.read_tag()?;
        if closing {
            return Err(PlistError(format!("意外的结束标签 </{tag}>")));
        }
        match tag.as_str() {
            "plist" => {
                if self_closing {
                    return Ok(PlValue::Null);
                }
                // Skip to first real value, then consume </plist>.
                let value = self.read_value()?;
                loop {
                    let (t, c, _) = self.read_tag()?;
                    if c && t == "plist" {
                        break;
                    }
                }
                Ok(value)
            }
            "dict" => {
                let mut map = BTreeMap::new();
                if self_closing {
                    return Ok(PlValue::Dict(map));
                }
                loop {
                    let (t, c, sc) = self.read_tag()?;
                    if c {
                        if t == "dict" {
                            break;
                        }
                        return Err(PlistError(format!("dict 中出现 </{t}>")));
                    }
                    if t != "key" {
                        return Err(PlistError(format!("dict 中期望 key，得到 {t}")));
                    }
                    let key = if sc {
                        String::new()
                    } else {
                        self.read_text_until_close("key")?
                    };
                    let value = self.read_value()?;
                    map.insert(key, value);
                }
                Ok(PlValue::Dict(map))
            }
            "array" => {
                let mut items = Vec::new();
                if self_closing {
                    return Ok(PlValue::Array(items));
                }
                loop {
                    // Peek for </array>.
                    self.skip_misc();
                    let rest = self.rest();
                    if rest.starts_with("</array>") {
                        self.pos += "</array>".len();
                        break;
                    }
                    if rest.starts_with("</") {
                        let (t, _, _) = self.read_tag()?;
                        return Err(PlistError(format!("array 中出现 </{t}>")));
                    }
                    items.push(self.read_value()?);
                }
                Ok(PlValue::Array(items))
            }
            "string" => {
                if self_closing {
                    Ok(PlValue::String(String::new()))
                } else {
                    let raw = self.read_text_until_close("string")?;
                    Ok(PlValue::String(raw))
                }
            }
            "integer" => {
                if self_closing {
                    return Ok(PlValue::Int(0));
                }
                let raw = self.read_text_until_close("integer")?;
                let t = raw.trim();
                let value = if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))
                {
                    i64::from_str_radix(hex, 16).map_err(|_| PlistError("非法整数".to_string()))?
                } else {
                    t.parse::<i64>()
                        .map_err(|_| PlistError("非法整数".to_string()))?
                };
                Ok(PlValue::Int(value))
            }
            "real" => {
                if self_closing {
                    return Ok(PlValue::Real(0.0));
                }
                let raw = self.read_text_until_close("real")?;
                Ok(PlValue::Real(
                    raw.trim()
                        .parse::<f64>()
                        .map_err(|_| PlistError("非法实数".to_string()))?,
                ))
            }
            "true" => {
                if !self_closing {
                    let _ = self.read_tag();
                }
                Ok(PlValue::Bool(true))
            }
            "false" => {
                if !self_closing {
                    let _ = self.read_tag();
                }
                Ok(PlValue::Bool(false))
            }
            "data" => {
                if self_closing {
                    return Ok(PlValue::Data(Vec::new()));
                }
                let raw = self.read_text_until_close("data")?;
                Ok(PlValue::Data(decode_base64(&raw)))
            }
            "date" => {
                if self_closing {
                    return Ok(PlValue::Date(0.0));
                }
                let raw = self.read_text_until_close("date")?;
                Ok(PlValue::Date(raw.trim().len() as f64))
            }
            other => Err(PlistError(format!("不支持的 plist 标签 <{other}>"))),
        }
    }
}

fn decode_entities(raw: &str) -> Result<String, PlistError> {
    if !raw.contains('&') {
        return Ok(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        rest = &rest[idx + 1..];
        let Some(end) = rest.find(';') else {
            out.push('&');
            break;
        };
        let ent = &rest[..end];
        rest = &rest[end + 1..];
        match ent {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                if let Ok(v) = u32::from_str_radix(&ent[2..], 16) {
                    if let Some(c) = char::from_u32(v) {
                        out.push(c);
                    }
                }
            }
            _ if ent.starts_with('#') => {
                if let Ok(v) = ent[1..].parse::<u32>() {
                    if let Some(c) = char::from_u32(v) {
                        out.push(c);
                    }
                }
            }
            _ => {
                out.push('&');
                out.push_str(ent);
                out.push(';');
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn decode_base64(raw: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in raw.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    out
}

fn parse_xml(src: &str) -> Result<PlValue, PlistError> {
    let mut p = XmlParser::new(src);
    // Find the first value inside <plist> or a bare root value.
    loop {
        p.skip_misc();
        let rest = p.rest();
        if rest.starts_with("</plist>") {
            return Err(PlistError("plist 为空".to_string()));
        }
        if rest.starts_with('<') {
            let start = p.pos;
            let tag_text = &rest[1..rest.find('>').unwrap_or(rest.len())];
            let is_decl = tag_text.starts_with('!') || tag_text.starts_with('?');
            if is_decl {
                let _ = p.read_tag();
                continue;
            }
            if tag_text.trim() == "plist" || tag_text.trim_start().starts_with("plist ") {
                let _ = p.read_tag();
                let value = p.read_value()?;
                // Consume closing </plist> if present.
                return Ok(value);
            }
            p.pos = start;
            return p.read_value();
        }
        return Err(PlistError("无法定位 plist 根元素".to_string()));
    }
}

// ---------------------------------------------------------------------------
// Binary plist (bplist00)
// ---------------------------------------------------------------------------

struct BinaryReader<'a> {
    bytes: &'a [u8],
    ref_size: u8,
    offsets: Vec<u64>,
    depth: usize,
}

fn be_uint(bytes: &[u8]) -> u64 {
    let mut v = 0u64;
    for b in bytes.iter().take(8) {
        v = (v << 8) | (*b as u64);
    }
    v
}

impl<'a> BinaryReader<'a> {
    fn offset(&self, index: u64) -> Result<u64, PlistError> {
        let idx = index as usize;
        if idx >= self.offsets.len() {
            return Err(PlistError("对象索引越界".to_string()));
        }
        let off = self.offsets[idx];
        if off >= self.bytes.len() as u64 {
            return Err(PlistError("对象偏移越界".to_string()));
        }
        Ok(off)
    }

    fn read_len(&self, pos: &mut usize, info: u8) -> Result<usize, PlistError> {
        if info < 0xF {
            return Ok(info as usize);
        }
        if *pos + 1 > self.bytes.len() {
            return Err(PlistError("长度标记越界".to_string()));
        }
        let marker = self.bytes[*pos];
        if marker & 0xF0 != 0x10 {
            return Err(PlistError("非法长度标记".to_string()));
        }
        let n = (marker & 0x0F) as usize + 1;
        *pos += 1;
        if *pos + n > self.bytes.len() {
            return Err(PlistError("长度越界".to_string()));
        }
        let v = be_uint(&self.bytes[*pos..*pos + n]);
        *pos += n;
        usize::try_from(v).map_err(|_| PlistError("长度过大".to_string()))
    }

    fn read_ref(&self, pos: &mut usize) -> Result<u64, PlistError> {
        let n = self.ref_size as usize;
        if n == 0 || n > 8 || *pos + n > self.bytes.len() {
            return Err(PlistError("引用越界".to_string()));
        }
        let v = be_uint(&self.bytes[*pos..*pos + n]);
        *pos += n;
        Ok(v)
    }

    fn value_at(&mut self, index: u64) -> Result<PlValue, PlistError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(PlistError("plist 嵌套过深".to_string()));
        }
        let res = self.value_at_inner(index);
        self.depth -= 1;
        res
    }

    fn value_at_inner(&mut self, index: u64) -> Result<PlValue, PlistError> {
        let mut pos = self.offset(index)? as usize;
        if pos >= self.bytes.len() {
            return Err(PlistError("对象位置越界".to_string()));
        }
        let marker = self.bytes[pos];
        pos += 1;
        let ty = marker >> 4;
        let info = marker & 0x0F;
        match ty {
            0x0 => match info {
                0x0 => Ok(PlValue::Null),
                0x8 => Ok(PlValue::Bool(false)),
                0x9 => Ok(PlValue::Bool(true)),
                _ => Ok(PlValue::Null),
            },
            0x1 => {
                let n = if info == 0xF { 8 } else { (info as usize) + 1 };
                if pos + n > self.bytes.len() {
                    return Err(PlistError("整数越界".to_string()));
                }
                let raw = &self.bytes[pos..pos + n];
                let mut v = be_uint(raw) as i64;
                // Sign-extend negative integers stored in < 8 bytes.
                if n < 8 {
                    let bits = n * 8;
                    let sign = 1i64 << (bits - 1);
                    if v & sign != 0 {
                        v |= !0i64 << bits;
                    }
                }
                Ok(PlValue::Int(v))
            }
            0x2 => {
                let n = 1usize << info;
                if pos + n > self.bytes.len() {
                    return Err(PlistError("实数越界".to_string()));
                }
                if n == 4 {
                    let v = f32::from_be_bytes([
                        self.bytes[pos],
                        self.bytes[pos + 1],
                        self.bytes[pos + 2],
                        self.bytes[pos + 3],
                    ]);
                    Ok(PlValue::Real(v as f64))
                } else if n == 8 {
                    let arr: [u8; 8] = self.bytes[pos..pos + 8]
                        .try_into()
                        .map_err(|_| PlistError("实数解析失败".to_string()))?;
                    Ok(PlValue::Real(f64::from_be_bytes(arr)))
                } else {
                    Err(PlistError("不支持的实数宽度".to_string()))
                }
            }
            0x3 => {
                if pos + 8 > self.bytes.len() {
                    return Err(PlistError("日期越界".to_string()));
                }
                let arr: [u8; 8] = self.bytes[pos..pos + 8]
                    .try_into()
                    .map_err(|_| PlistError("日期解析失败".to_string()))?;
                Ok(PlValue::Date(f64::from_be_bytes(arr)))
            }
            0x4 => {
                let len = self.read_len(&mut pos, info)?;
                if pos + len > self.bytes.len() {
                    return Err(PlistError("数据越界".to_string()));
                }
                Ok(PlValue::Data(self.bytes[pos..pos + len].to_vec()))
            }
            0x5 => {
                let len = self.read_len(&mut pos, info)?;
                if pos + len > self.bytes.len() {
                    return Err(PlistError("字符串越界".to_string()));
                }
                Ok(PlValue::String(
                    String::from_utf8_lossy(&self.bytes[pos..pos + len]).into_owned(),
                ))
            }
            0x6 => {
                let len = self.read_len(&mut pos, info)?;
                let nbytes = len.saturating_mul(2);
                if pos + nbytes > self.bytes.len() {
                    return Err(PlistError("UTF-16 字符串越界".to_string()));
                }
                let units: Vec<u16> = self.bytes[pos..pos + nbytes]
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                Ok(PlValue::String(String::from_utf16_lossy(&units)))
            }
            0x8 => {
                let n = (info as usize) + 1;
                if pos + n > self.bytes.len() {
                    return Err(PlistError("UID 越界".to_string()));
                }
                Ok(PlValue::Uid(be_uint(&self.bytes[pos..pos + n])))
            }
            0xA | 0xC => {
                let count = self.read_len(&mut pos, info)?;
                let mut items = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    let r = self.read_ref(&mut pos)?;
                    items.push(self.value_at(r)?);
                }
                Ok(PlValue::Array(items))
            }
            0xD => {
                let count = self.read_len(&mut pos, info)?;
                let mut keys = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    keys.push(self.read_ref(&mut pos)?);
                }
                let mut vals = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    vals.push(self.read_ref(&mut pos)?);
                }
                let mut map = BTreeMap::new();
                for (k, v) in keys.into_iter().zip(vals) {
                    let key = match self.value_at(k)? {
                        PlValue::String(s) => s,
                        _ => continue,
                    };
                    let value = self.value_at(v)?;
                    map.insert(key, value);
                }
                Ok(PlValue::Dict(map))
            }
            other => Err(PlistError(format!("不支持的 bplist 类型 {other:#x}"))),
        }
    }
}

fn parse_binary(bytes: &[u8]) -> Result<PlValue, PlistError> {
    if bytes.len() < 8 + 32 || !bytes.starts_with(b"bplist00") {
        return Err(PlistError("bplist 头部无效".to_string()));
    }
    let trailer = &bytes[bytes.len() - 32..];
    let offset_size = trailer[6];
    let ref_size = trailer[7];
    let num_objects = be_uint(&trailer[8..16]);
    let top_object = be_uint(&trailer[16..24]);
    let offset_table = be_uint(&trailer[24..32]);
    if offset_size == 0 || offset_size > 8 || num_objects == 0 {
        return Err(PlistError("bplist trailer 无效".to_string()));
    }
    let count = usize::try_from(num_objects).map_err(|_| PlistError("对象数过大".to_string()))?;
    if count > bytes.len() {
        return Err(PlistError("对象数异常".to_string()));
    }
    let table_end = offset_table
        .checked_add((count as u64).saturating_mul(offset_size as u64))
        .ok_or_else(|| PlistError("偏移表溢出".to_string()))?;
    if table_end as usize > bytes.len() {
        return Err(PlistError("偏移表越界".to_string()));
    }
    let mut offsets = Vec::with_capacity(count);
    let mut p = offset_table as usize;
    for _ in 0..count {
        let v = be_uint(&bytes[p..p + offset_size as usize]);
        offsets.push(v);
        p += offset_size as usize;
    }
    let mut reader = BinaryReader {
        bytes,
        ref_size,
        offsets,
        depth: 0,
    };
    reader.value_at(top_object)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xml_dict_with_entities_and_arrays() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>com.example.demo &amp; co</string>
  <key>CFBundleShortVersionString</key>
  <string>1.2.3</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>Count</key>
  <integer>42</integer>
  <key>List</key>
  <array><string>one</string><string>two</string></array>
  <key>Groups</key>
  <array/>
</dict>
</plist>"#;
        let v = parse_plist(xml.as_bytes()).unwrap();
        assert_eq!(
            v.get_str("CFBundleIdentifier"),
            Some("com.example.demo & co")
        );
        assert_eq!(v.get_str("CFBundleShortVersionString"), Some("1.2.3"));
        assert_eq!(
            v.get("NSHighResolutionCapable").and_then(|b| b.as_bool()),
            Some(true)
        );
        assert_eq!(v.get("Count").and_then(|c| c.as_i64()), Some(42));
        assert_eq!(v.get_strings("List"), vec!["one", "two"]);
        assert!(v.get_strings("Groups").is_empty());
    }

    #[test]
    fn rejects_garbage_and_deep_nesting() {
        assert!(parse_plist(b"not a plist").is_err());
        let mut deep = String::from("<plist><array>");
        for _ in 0..100 {
            deep.push_str("<array>");
        }
        deep.push_str("</array></plist>");
        assert!(parse_plist(deep.as_bytes()).is_err());
    }

    #[test]
    fn parses_binary_plist_fixture() {
        // Hand-built bplist00 with one dict: {"CFBundleIdentifier": "com.test.app"}
        // objects: 0 = dict(1 key,1 val), 1 = "CFBundleIdentifier" (ascii),
        // 2 = "com.test.app" (ascii). Offsets start after 8-byte header.
        let mut obj = Vec::new();
        let mut offsets = Vec::new();
        let base = 8usize;
        // object 0: dict with 1 entry
        offsets.push(base as u64);
        obj.push(0xD1u8);
        obj.push(0x01u8); // key ref 1
        obj.push(0x02u8); // value ref 2
                          // object 1: ascii "CFBundleIdentifier" (18 chars)
        offsets.push((base + obj.len()) as u64);
        obj.push(0x5F);
        obj.push(0x10);
        obj.push(18);
        obj.extend_from_slice(b"CFBundleIdentifier");
        // object 2: ascii "com.test.app" (12 chars)
        offsets.push((base + obj.len()) as u64);
        obj.push(0x50 | 12);
        obj.extend_from_slice(b"com.test.app");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"bplist00");
        bytes.extend_from_slice(&obj);
        let offset_table = bytes.len() as u64;
        for o in &offsets {
            bytes.push(*o as u8);
        }
        bytes.extend_from_slice(&[0u8; 6]);
        bytes.push(1); // offset size
        bytes.push(1); // ref size
        bytes.extend_from_slice(&3u64.to_be_bytes());
        bytes.extend_from_slice(&0u64.to_be_bytes());
        bytes.extend_from_slice(&offset_table.to_be_bytes());
        let v = parse_plist(&bytes).unwrap();
        assert_eq!(v.get_str("CFBundleIdentifier"), Some("com.test.app"));
    }
}
