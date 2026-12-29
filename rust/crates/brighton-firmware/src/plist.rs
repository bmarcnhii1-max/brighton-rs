//! Minimal pure-Rust property list support (binary `bplist00` and XML)
//! sufficient for `RootFilesystemBuilder` and `RootFilesystemRecipe`.
//!
//! Binary plists are read and written in the standard CoreFoundation
//! `bplist00` format. Dictionaries preserve key ordering through a
//! `BTreeMap` (sorted), which also gives order-independent dictionary
//! equality like `NSDictionary`.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum PlistValue {
    Dictionary(BTreeMap<String, PlistValue>),
    Array(Vec<PlistValue>),
    String(String),
    Integer(i64),
    Real(f64),
    Bool(bool),
    Data(Vec<u8>),
    /// Seconds since 2001-01-01T00:00:00Z (CoreFoundation absolute time).
    Date(f64),
    Uid(u64),
    Null,
}

impl PlistValue {
    pub fn dictionary() -> Self {
        Self::Dictionary(BTreeMap::new())
    }

    pub fn array(items: impl IntoIterator<Item = PlistValue>) -> Self {
        Self::Array(items.into_iter().collect())
    }

    pub fn as_dictionary(&self) -> Option<&BTreeMap<String, PlistValue>> {
        match self {
            Self::Dictionary(values) => Some(values),
            _ => None,
        }
    }

    pub fn as_dictionary_mut(&mut self) -> Option<&mut BTreeMap<String, PlistValue>> {
        match self {
            Self::Dictionary(values) => Some(values),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[PlistValue]> {
        match self {
            Self::Array(values) => Some(values),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_data(&self) -> Option<&[u8]> {
        match self {
            Self::Data(value) => Some(value),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&PlistValue> {
        self.as_dictionary().and_then(|values| values.get(key))
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut PlistValue> {
        self.as_dictionary_mut().and_then(|values| values.get_mut(key))
    }

    /// Inserts a dictionary entry. Returns the previous value, or `None`
    /// when `self` is not a dictionary or the key was absent.
    pub fn insert(&mut self, key: impl Into<String>, value: PlistValue) -> Option<PlistValue> {
        self.as_dictionary_mut()
            .and_then(|values| values.insert(key.into(), value))
    }

    /// Removes a dictionary entry, if present.
    pub fn remove(&mut self, key: &str) -> Option<PlistValue> {
        self.as_dictionary_mut().and_then(|values| values.remove(key))
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
}

impl From<&str> for PlistValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for PlistValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<bool> for PlistValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for PlistValue {
    fn from(value: i64) -> Self {
        Self::Integer(value)
    }
}

impl From<i32> for PlistValue {
    fn from(value: i32) -> Self {
        Self::Integer(i64::from(value))
    }
}

impl From<u32> for PlistValue {
    fn from(value: u32) -> Self {
        Self::Integer(i64::from(value))
    }
}

impl From<f64> for PlistValue {
    fn from(value: f64) -> Self {
        Self::Real(value)
    }
}

impl From<Vec<u8>> for PlistValue {
    fn from(value: Vec<u8>) -> Self {
        Self::Data(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlistError {
    Malformed(String),
    Unsupported(String),
}

impl PlistError {
    pub fn malformed(what: impl Into<String>) -> Self {
        Self::Malformed(what.into())
    }

    pub fn unsupported(what: impl Into<String>) -> Self {
        Self::Unsupported(what.into())
    }
}

impl fmt::Display for PlistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(what) => write!(f, "malformed property list: {what}"),
            Self::Unsupported(what) => write!(f, "unsupported property list: {what}"),
        }
    }
}

impl std::error::Error for PlistError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlistFormat {
    Binary,
    Xml,
}

/// Parses either a binary (`bplist00`) or XML property list, returning the
/// value and the format it was stored in.
pub fn parse(bytes: &[u8]) -> Result<(PlistValue, PlistFormat), PlistError> {
    if bytes.starts_with(b"bplist00") {
        Ok((parse_binary(bytes)?, PlistFormat::Binary))
    } else {
        Ok((parse_xml(bytes)?, PlistFormat::Xml))
    }
}

/// Parses a binary property list dictionary; errors when the top-level
/// object is not a dictionary.
pub fn parse_dictionary(
    bytes: &[u8],
) -> Result<(BTreeMap<String, PlistValue>, PlistFormat), PlistError> {
    let (value, format) = parse(bytes)?;
    match value {
        PlistValue::Dictionary(values) => Ok((values, format)),
        _ => Err(PlistError::malformed("top-level object is not a dictionary")),
    }
}

pub fn serialize(value: &PlistValue) -> Result<Vec<u8>, PlistError> {
    serialize_binary(value)
}

pub fn serialize_with_format(
    value: &PlistValue,
    format: PlistFormat,
) -> Result<Vec<u8>, PlistError> {
    match format {
        PlistFormat::Binary => serialize_binary(value),
        PlistFormat::Xml => serialize_xml(value),
    }
}

// ---------------------------------------------------------------------------
// Binary plist reader
// ---------------------------------------------------------------------------

fn read_be(bytes: &[u8], offset: usize, size: usize) -> Result<u64, PlistError> {
    if size == 0 || size > 8 || offset.checked_add(size).map_or(true, |end| end > bytes.len()) {
        return Err(PlistError::malformed("binary plist bounds"));
    }
    let mut value = 0u64;
    for index in 0..size {
        value = (value << 8) | u64::from(bytes[offset + index]);
    }
    Ok(value)
}

fn read_be_u64_at(bytes: &[u8], offset: usize) -> Result<u64, PlistError> {
    let end = offset
        .checked_add(8)
        .ok_or_else(|| PlistError::malformed("binary plist offset"))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| PlistError::malformed("binary plist trailer truncated"))?;
    let mut value = 0u64;
    for &byte in slice {
        value = (value << 8) | u64::from(byte);
    }
    Ok(value)
}

struct BinaryReader<'a> {
    bytes: &'a [u8],
    offset_table_offset: usize,
    object_count: usize,
    ref_size: usize,
    offsets: Vec<usize>,
    cache: BTreeMap<usize, PlistValue>,
    active: Vec<usize>,
}

impl<'a> BinaryReader<'a> {
    fn parse_integer_at(&self, position: usize) -> Result<(i64, usize), PlistError> {
        let marker = *self
            .bytes
            .get(position)
            .ok_or_else(|| PlistError::malformed("truncated integer object"))?;
        if marker >> 4 != 0x1 {
            return Err(PlistError::malformed(
                "extended length is not an integer object",
            ));
        }
        let count = 1usize << (marker & 0x0F);
        if count > 8 {
            return Err(PlistError::unsupported("integer width"));
        }
        let start = position + 1;
        let end = start + count;
        let raw = self
            .bytes
            .get(start..end)
            .ok_or_else(|| PlistError::malformed("truncated integer object"))?;
        let mut unsigned = 0u64;
        for &byte in raw {
            unsigned = (unsigned << 8) | u64::from(byte);
        }
        let value = if count == 8 {
            unsigned as i64
        } else {
            i64::try_from(unsigned)
                .map_err(|_| PlistError::malformed("integer object out of range"))?
        };
        Ok((value, end))
    }

    fn read_length(&self, position: usize, info: u8) -> Result<(usize, usize), PlistError> {
        if info != 0x0F {
            return Ok((usize::from(info), position));
        }
        let (length, next) = self.parse_integer_at(position)?;
        if length < 0 {
            return Err(PlistError::malformed("negative object length"));
        }
        let length = usize::try_from(length)
            .map_err(|_| PlistError::malformed("object length out of range"))?;
        Ok((length, next))
    }

    fn parse_object(&mut self, offset: usize, depth: usize) -> Result<PlistValue, PlistError> {
        if depth > 512 {
            return Err(PlistError::malformed("property list nesting is too deep"));
        }
        if offset < 8 || offset >= self.offset_table_offset {
            return Err(PlistError::malformed("object offset outside object area"));
        }
        if let Some(value) = self.cache.get(&offset) {
            return Ok(value.clone());
        }
        if self.active.contains(&offset) {
            return Err(PlistError::malformed("property list contains a cycle"));
        }
        self.active.push(offset);
        let result = self.parse_object_uncached(offset, depth);
        self.active.pop();
        let value = result?;
        self.cache.insert(offset, value.clone());
        Ok(value)
    }

    fn parse_object_uncached(
        &mut self,
        offset: usize,
        depth: usize,
    ) -> Result<PlistValue, PlistError> {
        let marker = *self
            .bytes
            .get(offset)
            .ok_or_else(|| PlistError::malformed("object offset past the end"))?;
        let kind = marker >> 4;
        let info = marker & 0x0F;
        match kind {
            0x0 => match info {
                0x0 => Ok(PlistValue::Null),
                0x8 => Ok(PlistValue::Bool(false)),
                0x9 => Ok(PlistValue::Bool(true)),
                _ => Err(PlistError::unsupported(format!(
                    "binary plist marker 0x{marker:02x}"
                ))),
            },
            0x1 => {
                let (value, _) = self.parse_integer_at(offset)?;
                Ok(PlistValue::Integer(value))
            }
            0x2 => {
                let size = 1usize << info;
                if size != 4 && size != 8 {
                    return Err(PlistError::malformed("real object size"));
                }
                let start = offset + 1;
                let end = start + size;
                let raw = self
                    .bytes
                    .get(start..end)
                    .ok_or_else(|| PlistError::malformed("truncated real object"))?;
                let value = if size == 4 {
                    f64::from(f32::from_bits(u32::from_be_bytes([
                        raw[0], raw[1], raw[2], raw[3],
                    ])))
                } else {
                    f64::from_bits(u64::from_be_bytes([
                        raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
                    ]))
                };
                Ok(PlistValue::Real(value))
            }
            0x3 => {
                if info != 0x3 {
                    return Err(PlistError::malformed("date object marker"));
                }
                let start = offset + 1;
                let end = start + 8;
                let raw = self
                    .bytes
                    .get(start..end)
                    .ok_or_else(|| PlistError::malformed("truncated date object"))?;
                let value = f64::from_bits(u64::from_be_bytes([
                    raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
                ]));
                Ok(PlistValue::Date(value))
            }
            0x4 => {
                let (length, start) = self.read_length(offset + 1, info)?;
                let end = start
                    .checked_add(length)
                    .ok_or_else(|| PlistError::malformed("data object length"))?;
                let data = self
                    .bytes
                    .get(start..end)
                    .ok_or_else(|| PlistError::malformed("truncated data object"))?;
                Ok(PlistValue::Data(data.to_vec()))
            }
            0x5 => {
                let (length, start) = self.read_length(offset + 1, info)?;
                let end = start
                    .checked_add(length)
                    .ok_or_else(|| PlistError::malformed("string object length"))?;
                let raw = self
                    .bytes
                    .get(start..end)
                    .ok_or_else(|| PlistError::malformed("truncated string object"))?;
                let text = String::from_utf8(raw.to_vec())
                    .map_err(|_| PlistError::malformed("ASCII string object isn't UTF-8"))?;
                Ok(PlistValue::String(text))
            }
            0x6 => {
                let (length, start) = self.read_length(offset + 1, info)?;
                let byte_length = length
                    .checked_mul(2)
                    .ok_or_else(|| PlistError::malformed("UTF-16 string length"))?;
                let end = start
                    .checked_add(byte_length)
                    .ok_or_else(|| PlistError::malformed("UTF-16 string length"))?;
                let raw = self
                    .bytes
                    .get(start..end)
                    .ok_or_else(|| PlistError::malformed("truncated UTF-16 string object"))?;
                let mut units = Vec::with_capacity(length);
                for pair in raw.chunks_exact(2) {
                    units.push(u16::from_be_bytes([pair[0], pair[1]]));
                }
                let text = String::from_utf16(&units)
                    .map_err(|_| PlistError::malformed("UTF-16 string object"))?;
                Ok(PlistValue::String(text))
            }
            0x8 => {
                let count = usize::from(info) + 1;
                if count > 8 {
                    return Err(PlistError::malformed("uid object size"));
                }
                let value = read_be(self.bytes, offset + 1, count)?;
                Ok(PlistValue::Uid(value))
            }
            0xA => {
                let (count, start) = self.read_length(offset + 1, info)?;
                let refs_bytes = count
                    .checked_mul(self.ref_size)
                    .ok_or_else(|| PlistError::malformed("array length"))?;
                let end = start
                    .checked_add(refs_bytes)
                    .ok_or_else(|| PlistError::malformed("array length"))?;
                if end > self.offset_table_offset {
                    return Err(PlistError::malformed("array refs past the object area"));
                }
                let mut values = Vec::with_capacity(count);
                for index in 0..count {
                    let reference = read_be(
                        self.bytes,
                        start + index * self.ref_size,
                        self.ref_size,
                    )? as usize;
                    if reference >= self.object_count {
                        return Err(PlistError::malformed("object reference out of range"));
                    }
                    let child_offset = self.offsets[reference];
                    values.push(self.parse_object(child_offset, depth + 1)?);
                }
                Ok(PlistValue::Array(values))
            }
            0xD => {
                let (count, start) = self.read_length(offset + 1, info)?;
                let refs_bytes = count
                    .checked_mul(self.ref_size)
                    .and_then(|bytes| bytes.checked_mul(2))
                    .ok_or_else(|| PlistError::malformed("dictionary length"))?;
                let end = start
                    .checked_add(refs_bytes)
                    .ok_or_else(|| PlistError::malformed("dictionary length"))?;
                if end > self.offset_table_offset {
                    return Err(PlistError::malformed("dictionary refs past the object area"));
                }
                let mut map = BTreeMap::new();
                for index in 0..count {
                    let key_ref = read_be(
                        self.bytes,
                        start + index * self.ref_size,
                        self.ref_size,
                    )? as usize;
                    let value_ref = read_be(
                        self.bytes,
                        start + (count + index) * self.ref_size,
                        self.ref_size,
                    )? as usize;
                    if key_ref >= self.object_count || value_ref >= self.object_count {
                        return Err(PlistError::malformed("object reference out of range"));
                    }
                    let key_offset = self.offsets[key_ref];
                    let key = match self.parse_object(key_offset, depth + 1)? {
                        PlistValue::String(key) => key,
                        _ => return Err(PlistError::malformed("dictionary key isn't a string")),
                    };
                    let value_offset = self.offsets[value_ref];
                    let value = self.parse_object(value_offset, depth + 1)?;
                    map.insert(key, value);
                }
                Ok(PlistValue::Dictionary(map))
            }
            0xC => Err(PlistError::unsupported("binary plist set objects")),
            other => Err(PlistError::unsupported(format!(
                "binary plist object type 0x{other:x}"
            ))),
        }
    }
}

pub fn parse_binary(bytes: &[u8]) -> Result<PlistValue, PlistError> {
    if bytes.len() < 8 + 32 || !bytes.starts_with(b"bplist00") {
        return Err(PlistError::malformed("not a bplist00 property list"));
    }
    let trailer_start = bytes.len() - 32;
    let trailer = &bytes[trailer_start..];
    let offset_size = usize::from(trailer[6]);
    let ref_size = usize::from(trailer[7]);
    if offset_size == 0 || offset_size > 8 || ref_size == 0 || ref_size > 8 {
        return Err(PlistError::malformed("binary plist trailer sizes"));
    }
    let object_count = usize::try_from(read_be_u64_at(trailer, 8)?)
        .map_err(|_| PlistError::malformed("object count"))?;
    let top_object = usize::try_from(read_be_u64_at(trailer, 16)?)
        .map_err(|_| PlistError::malformed("top object"))?;
    let offset_table_offset = usize::try_from(read_be_u64_at(trailer, 24)?)
        .map_err(|_| PlistError::malformed("offset table offset"))?;
    if object_count == 0 || top_object >= object_count {
        return Err(PlistError::malformed("binary plist object count"));
    }
    let table_bytes = object_count
        .checked_mul(offset_size)
        .ok_or_else(|| PlistError::malformed("offset table size"))?;
    let table_end = offset_table_offset
        .checked_add(table_bytes)
        .ok_or_else(|| PlistError::malformed("offset table size"))?;
    if offset_table_offset < 8 || table_end > trailer_start {
        return Err(PlistError::malformed("binary plist offset table bounds"));
    }
    let mut offsets = Vec::with_capacity(object_count);
    for index in 0..object_count {
        let offset = read_be(
            bytes,
            offset_table_offset + index * offset_size,
            offset_size,
        )? as usize;
        if offset < 8 || offset >= offset_table_offset {
            return Err(PlistError::malformed("binary plist object offset"));
        }
        offsets.push(offset);
    }
    let mut reader = BinaryReader {
        bytes,
        offset_table_offset,
        object_count,
        ref_size,
        offsets,
        cache: BTreeMap::new(),
        active: Vec::new(),
    };
    reader.parse_object(reader.offsets[top_object], 0)
}

// ---------------------------------------------------------------------------
// Binary plist writer
// ---------------------------------------------------------------------------

enum FlatObject {
    Null,
    Bool(bool),
    Integer(i64),
    Real(f64),
    Date(f64),
    Data(Vec<u8>),
    Ascii(Vec<u8>),
    Utf16(Vec<u16>),
    Array(Vec<usize>),
    Dictionary(Vec<(usize, usize)>),
    Uid(u64),
}

fn flatten(value: &PlistValue, objects: &mut Vec<FlatObject>) -> usize {
    let id = objects.len();
    objects.push(FlatObject::Null);
    let flat = match value {
        PlistValue::Dictionary(map) => {
            let mut pairs = Vec::with_capacity(map.len());
            for (key, val) in map {
                let key_id = flatten(&PlistValue::String(key.clone()), objects);
                let value_id = flatten(val, objects);
                pairs.push((key_id, value_id));
            }
            FlatObject::Dictionary(pairs)
        }
        PlistValue::Array(items) => {
            let ids = items.iter().map(|item| flatten(item, objects)).collect();
            FlatObject::Array(ids)
        }
        PlistValue::String(text) => {
            if text.is_ascii() {
                FlatObject::Ascii(text.as_bytes().to_vec())
            } else {
                FlatObject::Utf16(text.encode_utf16().collect())
            }
        }
        PlistValue::Integer(number) => FlatObject::Integer(*number),
        PlistValue::Real(number) => FlatObject::Real(*number),
        PlistValue::Bool(flag) => FlatObject::Bool(*flag),
        PlistValue::Data(bytes) => FlatObject::Data(bytes.clone()),
        PlistValue::Date(value) => FlatObject::Date(*value),
        PlistValue::Uid(value) => FlatObject::Uid(*value),
        PlistValue::Null => FlatObject::Null,
    };
    objects[id] = flat;
    id
}

fn encode_integer_marker(value: i64) -> Vec<u8> {
    if value < 0 {
        let mut out = vec![0x13];
        out.extend_from_slice(&(value as u64).to_be_bytes());
        return out;
    }
    let value = value as u64;
    if value <= 0xFF {
        vec![0x10, value as u8]
    } else if value <= 0xFFFF {
        let mut out = vec![0x11];
        out.extend_from_slice(&(value as u16).to_be_bytes());
        out
    } else if value <= 0xFFFF_FFFF {
        let mut out = vec![0x12];
        out.extend_from_slice(&(value as u32).to_be_bytes());
        out
    } else {
        let mut out = vec![0x13];
        out.extend_from_slice(&value.to_be_bytes());
        out
    }
}

fn encode_length(marker_base: u8, count: usize, out: &mut Vec<u8>) -> Result<(), PlistError> {
    if count < 15 {
        out.push(marker_base | count as u8);
    } else {
        let count = i64::try_from(count)
            .map_err(|_| PlistError::unsupported("property list object too large"))?;
        out.push(marker_base | 0x0F);
        out.extend_from_slice(&encode_integer_marker(count));
    }
    Ok(())
}

fn encode_ref(out: &mut Vec<u8>, reference: usize, ref_size: usize) {
    let value = reference as u64;
    for shift in (0..ref_size).rev() {
        out.push((value >> (shift * 8)) as u8);
    }
}

fn encode_flat(object: &FlatObject, ref_size: usize, out: &mut Vec<u8>) -> Result<(), PlistError> {
    match object {
        FlatObject::Null => out.push(0x00),
        FlatObject::Bool(false) => out.push(0x08),
        FlatObject::Bool(true) => out.push(0x09),
        FlatObject::Integer(value) => out.extend_from_slice(&encode_integer_marker(*value)),
        FlatObject::Real(value) => {
            out.push(0x23);
            out.extend_from_slice(&value.to_bits().to_be_bytes());
        }
        FlatObject::Date(value) => {
            out.push(0x33);
            out.extend_from_slice(&value.to_bits().to_be_bytes());
        }
        FlatObject::Data(bytes) => {
            encode_length(0x40, bytes.len(), out)?;
            out.extend_from_slice(bytes);
        }
        FlatObject::Ascii(bytes) => {
            encode_length(0x50, bytes.len(), out)?;
            out.extend_from_slice(bytes);
        }
        FlatObject::Utf16(units) => {
            encode_length(0x60, units.len(), out)?;
            for &unit in units {
                out.extend_from_slice(&unit.to_be_bytes());
            }
        }
        FlatObject::Array(references) => {
            encode_length(0xA0, references.len(), out)?;
            for &reference in references {
                encode_ref(out, reference, ref_size);
            }
        }
        FlatObject::Dictionary(pairs) => {
            encode_length(0xD0, pairs.len(), out)?;
            for &(key, _) in pairs {
                encode_ref(out, key, ref_size);
            }
            for &(_, value) in pairs {
                encode_ref(out, value, ref_size);
            }
        }
        FlatObject::Uid(value) => {
            let bytes = if *value <= 0xFF {
                1
            } else if *value <= 0xFFFF {
                2
            } else if *value <= 0xFFFF_FFFF {
                4
            } else {
                8
            };
            out.push(0x80 | (bytes as u8 - 1));
            for shift in (0..bytes).rev() {
                out.push((*value >> (shift * 8)) as u8);
            }
        }
    }
    Ok(())
}

pub fn serialize_binary(value: &PlistValue) -> Result<Vec<u8>, PlistError> {
    let mut objects = Vec::new();
    flatten(value, &mut objects);
    if objects.is_empty() {
        return Err(PlistError::malformed("empty property list"));
    }
    let object_count = objects.len();
    let mut ref_size = 1usize;
    while ref_size < 8 && (1u64 << (8 * ref_size)) < object_count as u64 {
        ref_size += 1;
    }
    let mut body = Vec::new();
    let mut offsets = Vec::with_capacity(object_count);
    for object in &objects {
        offsets.push(8 + body.len());
        encode_flat(object, ref_size, &mut body)?;
    }
    let offset_table_offset = 8 + body.len();
    let mut offset_size = 1usize;
    while offset_size < 8 && offset_table_offset as u64 >= (1u64 << (8 * offset_size)) {
        offset_size += 1;
    }
    let mut out = Vec::with_capacity(offset_table_offset + object_count * offset_size + 32);
    out.extend_from_slice(b"bplist00");
    out.extend_from_slice(&body);
    for offset in offsets {
        encode_ref(&mut out, offset, offset_size);
    }
    out.extend_from_slice(&[0u8; 6]); // 5 unused bytes + sortVersion
    out.push(offset_size as u8);
    out.push(ref_size as u8);
    out.extend_from_slice(&(object_count as u64).to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes()); // top object
    out.extend_from_slice(&(offset_table_offset as u64).to_be_bytes());
    Ok(out)
}

// ---------------------------------------------------------------------------
// XML plist reader
// ---------------------------------------------------------------------------

struct XmlReader<'a> {
    input: &'a str,
    position: usize,
}

impl<'a> XmlReader<'a> {
    fn new(input: &'a str) -> Self {
        let input = input.strip_prefix('\u{feff}').unwrap_or(input);
        Self { input, position: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.position..]
    }

    fn starts_with(&self, text: &str) -> bool {
        self.rest().starts_with(text)
    }

    fn skip_whitespace(&mut self) {
        while let Some(character) = self.rest().chars().next() {
            if character.is_whitespace() {
                self.position += character.len_utf8();
            } else {
                break;
            }
        }
    }

    fn skip_misc(&mut self) -> Result<(), PlistError> {
        loop {
            self.skip_whitespace();
            if self.starts_with("<?") {
                let end = self
                    .rest()
                    .find("?>")
                    .ok_or_else(|| PlistError::malformed("unterminated XML processing instruction"))?;
                self.position += end + 2;
            } else if self.starts_with("<!--") {
                let end = self
                    .rest()
                    .find("-->")
                    .ok_or_else(|| PlistError::malformed("unterminated XML comment"))?;
                self.position += end + 3;
            } else if self.starts_with("<!DOCTYPE") {
                let end = self
                    .rest()
                    .find('>')
                    .ok_or_else(|| PlistError::malformed("unterminated XML doctype"))?;
                self.position += end + 1;
            } else {
                return Ok(());
            }
        }
    }

    /// Reads `<name ...>` (or `<name .../>`), returning the tag name and
    /// whether it was self-closing.
    fn read_open_tag(&mut self) -> Result<(String, bool), PlistError> {
        if !self.starts_with("<") {
            return Err(PlistError::malformed("expected XML tag"));
        }
        let end = self
            .rest()
            .find('>')
            .ok_or_else(|| PlistError::malformed("unterminated XML tag"))?;
        let content = self.rest()[1..end].trim();
        self.position += end + 1;
        if content.starts_with('/') || content.starts_with('!') || content.starts_with('?') {
            return Err(PlistError::malformed("unexpected XML tag"));
        }
        let self_closing = content.ends_with('/');
        let content = content.trim_end_matches('/').trim();
        let name = content
            .split_whitespace()
            .next()
            .ok_or_else(|| PlistError::malformed("empty XML tag"))?
            .to_owned();
        Ok((name, self_closing))
    }

    fn expect_close(&mut self, name: &str) -> Result<(), PlistError> {
        self.skip_whitespace();
        if !self.starts_with("</") {
            return Err(PlistError::malformed(format!(
                "expected closing tag </{name}>"
            )));
        }
        let end = self
            .rest()
            .find('>')
            .ok_or_else(|| PlistError::malformed("unterminated closing XML tag"))?;
        let content = self.rest()[2..end].trim();
        if content != name {
            return Err(PlistError::malformed(format!(
                "expected closing tag </{name}>, found </{content}>"
            )));
        }
        self.position += end + 1;
        Ok(())
    }

    fn read_text_until_close(&mut self, name: &str) -> Result<String, PlistError> {
        let close = format!("</{name}>");
        let index = self
            .rest()
            .find(&close)
            .ok_or_else(|| PlistError::malformed(format!("missing closing tag </{name}>")))?;
        let text = &self.rest()[..index];
        self.position += index + close.len();
        xml_unescape(text)
    }

    fn parse_key(&mut self) -> Result<String, PlistError> {
        self.skip_misc()?;
        let (name, self_closing) = self.read_open_tag()?;
        if name != "key" {
            return Err(PlistError::malformed(format!(
                "expected <key> in dictionary, found <{name}>"
            )));
        }
        if self_closing {
            return Ok(String::new());
        }
        self.read_text_until_close("key")
    }

    fn parse_value(&mut self, depth: usize) -> Result<PlistValue, PlistError> {
        if depth > 512 {
            return Err(PlistError::malformed("property list nesting is too deep"));
        }
        self.skip_misc()?;
        let (name, self_closing) = self.read_open_tag()?;
        match name.as_str() {
            "dict" => {
                let mut map = BTreeMap::new();
                if self_closing {
                    return Ok(PlistValue::Dictionary(map));
                }
                loop {
                    self.skip_misc()?;
                    if self.starts_with("</dict>") {
                        self.expect_close("dict")?;
                        break;
                    }
                    let key = self.parse_key()?;
                    let value = self.parse_value(depth + 1)?;
                    map.insert(key, value);
                }
                Ok(PlistValue::Dictionary(map))
            }
            "array" => {
                let mut values = Vec::new();
                if self_closing {
                    return Ok(PlistValue::Array(values));
                }
                loop {
                    self.skip_misc()?;
                    if self.starts_with("</array>") {
                        self.expect_close("array")?;
                        break;
                    }
                    values.push(self.parse_value(depth + 1)?);
                }
                Ok(PlistValue::Array(values))
            }
            "string" => {
                if self_closing {
                    Ok(PlistValue::String(String::new()))
                } else {
                    Ok(PlistValue::String(self.read_text_until_close("string")?))
                }
            }
            "integer" => {
                let text = if self_closing {
                    String::new()
                } else {
                    self.read_text_until_close("integer")?
                };
                let text = text.trim();
                let value = if let Some(hex) = text
                    .strip_prefix("0x")
                    .or_else(|| text.strip_prefix("0X"))
                {
                    i64::from_str_radix(hex, 16)
                } else if let Some(hex) = text
                    .strip_prefix("-0x")
                    .or_else(|| text.strip_prefix("-0X"))
                {
                    i64::from_str_radix(hex, 16).map(|value| -value)
                } else {
                    text.parse::<i64>()
                }
                .map_err(|_| PlistError::malformed("invalid integer in property list"))?;
                Ok(PlistValue::Integer(value))
            }
            "real" => {
                let text = if self_closing {
                    String::new()
                } else {
                    self.read_text_until_close("real")?
                };
                let value = text
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| PlistError::malformed("invalid real in property list"))?;
                Ok(PlistValue::Real(value))
            }
            "true" => {
                if !self_closing {
                    self.expect_close("true")?;
                }
                Ok(PlistValue::Bool(true))
            }
            "false" => {
                if !self_closing {
                    self.expect_close("false")?;
                }
                Ok(PlistValue::Bool(false))
            }
            "data" => {
                let text = if self_closing {
                    String::new()
                } else {
                    self.read_text_until_close("data")?
                };
                let filtered: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                let bytes = base64_decode(&filtered)?;
                Ok(PlistValue::Data(bytes))
            }
            "date" => {
                let text = if self_closing {
                    String::new()
                } else {
                    self.read_text_until_close("date")?
                };
                Ok(PlistValue::Date(parse_iso8601_date(text.trim())?))
            }
            other => Err(PlistError::unsupported(format!(
                "XML plist tag <{other}>"
            ))),
        }
    }
}

pub fn parse_xml(bytes: &[u8]) -> Result<PlistValue, PlistError> {
    let input = std::str::from_utf8(bytes)
        .map_err(|_| PlistError::malformed("XML property list isn't UTF-8"))?;
    let mut reader = XmlReader::new(input);
    reader.skip_misc()?;
    let (name, self_closing) = reader.read_open_tag()?;
    if name != "plist" {
        return Err(PlistError::malformed("missing <plist> root element"));
    }
    if self_closing {
        return Err(PlistError::malformed("empty <plist> root element"));
    }
    let value = reader.parse_value(0)?;
    reader.skip_misc()?;
    reader.expect_close("plist")?;
    reader.skip_misc()?;
    if !reader.rest().is_empty() {
        return Err(PlistError::malformed("trailing data after </plist>"));
    }
    Ok(value)
}

fn xml_unescape(text: &str) -> Result<String, PlistError> {
    if !text.contains('&') {
        return Ok(text.to_owned());
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        let end = after
            .find(';')
            .ok_or_else(|| PlistError::malformed("unterminated XML entity"))?;
        let entity = &after[..end];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let value = u32::from_str_radix(&entity[2..], 16)
                    .map_err(|_| PlistError::malformed("invalid XML character reference"))?;
                let character = char::from_u32(value)
                    .ok_or_else(|| PlistError::malformed("invalid XML character reference"))?;
                out.push(character);
            }
            _ if entity.starts_with('#') => {
                let value = entity[1..]
                    .parse::<u32>()
                    .map_err(|_| PlistError::malformed("invalid XML character reference"))?;
                let character = char::from_u32(value)
                    .ok_or_else(|| PlistError::malformed("invalid XML character reference"))?;
                out.push(character);
            }
            _ => return Err(PlistError::malformed("unknown XML entity")),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(character),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// XML plist writer
// ---------------------------------------------------------------------------

fn write_xml_value(value: &PlistValue, indent: usize, out: &mut String) -> Result<(), PlistError> {
    let padding = "  ".repeat(indent);
    match value {
        PlistValue::Dictionary(map) => {
            if map.is_empty() {
                out.push_str(&format!("{padding}<dict/>\n"));
                return Ok(());
            }
            out.push_str(&format!("{padding}<dict>\n"));
            for (key, item) in map {
                out.push_str(&format!(
                    "{padding}  <key>{}</key>\n",
                    xml_escape(key)
                ));
                write_xml_value(item, indent + 1, out)?;
            }
            out.push_str(&format!("{padding}</dict>\n"));
        }
        PlistValue::Array(items) => {
            if items.is_empty() {
                out.push_str(&format!("{padding}<array/>\n"));
                return Ok(());
            }
            out.push_str(&format!("{padding}<array>\n"));
            for item in items {
                write_xml_value(item, indent + 1, out)?;
            }
            out.push_str(&format!("{padding}</array>\n"));
        }
        PlistValue::String(text) => {
            out.push_str(&format!(
                "{padding}<string>{}</string>\n",
                xml_escape(text)
            ));
        }
        PlistValue::Integer(number) => {
            out.push_str(&format!("{padding}<integer>{number}</integer>\n"));
        }
        PlistValue::Real(number) => {
            if !number.is_finite() {
                return Err(PlistError::unsupported(
                    "non-finite real in XML property list",
                ));
            }
            let mut text = format!("{number}");
            if !text.contains('.') && !text.contains('e') && !text.contains('E') {
                text.push_str(".0");
            }
            out.push_str(&format!("{padding}<real>{text}</real>\n"));
        }
        PlistValue::Bool(true) => out.push_str(&format!("{padding}<true/>\n")),
        PlistValue::Bool(false) => out.push_str(&format!("{padding}<false/>\n")),
        PlistValue::Data(bytes) => {
            out.push_str(&format!(
                "{padding}<data>{}</data>\n",
                base64_encode(bytes)
            ));
        }
        PlistValue::Date(value) => {
            out.push_str(&format!(
                "{padding}<date>{}</date>\n",
                format_iso8601_date(*value)?
            ));
        }
        PlistValue::Uid(_) => {
            return Err(PlistError::unsupported(
                "uid is not representable in XML property lists",
            ))
        }
        PlistValue::Null => {
            return Err(PlistError::unsupported(
                "null is not representable in XML property lists",
            ))
        }
    }
    Ok(())
}

pub fn serialize_xml(value: &PlistValue) -> Result<Vec<u8>, PlistError> {
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n");
    out.push_str("<plist version=\"1.0\">\n");
    write_xml_value(value, 0, &mut out)?;
    out.push_str("</plist>\n");
    Ok(out.into_bytes())
}

// ---------------------------------------------------------------------------
// Base64 and date helpers
// ---------------------------------------------------------------------------

const BASE64_TABLE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let a = u32::from(chunk[0]);
        let b = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let c = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (a << 16) | (b << 8) | c;
        out.push(BASE64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(BASE64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn base64_decode(text: &str) -> Result<Vec<u8>, PlistError> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return Err(PlistError::malformed("base64 data length"));
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks_exact(4) {
        let mut values = [0u8; 4];
        let mut padding = 0usize;
        for (index, &byte) in chunk.iter().enumerate() {
            if byte == b'=' {
                if index < 2 {
                    return Err(PlistError::malformed("invalid base64 padding"));
                }
                padding += 1;
                values[index] = 0;
            } else {
                if padding > 0 {
                    return Err(PlistError::malformed("invalid base64 padding"));
                }
                values[index] = base64_value(byte)
                    .ok_or_else(|| PlistError::malformed("invalid base64 character"))?;
            }
        }
        if padding > 2 {
            return Err(PlistError::malformed("invalid base64 padding"));
        }
        let triple = (u32::from(values[0]) << 18)
            | (u32::from(values[1]) << 12)
            | (u32::from(values[2]) << 6)
            | u32::from(values[3]);
        out.push((triple >> 16) as u8);
        if padding < 2 {
            out.push((triple >> 8) as u8);
        }
        if padding < 1 {
            out.push(triple as u8);
        }
    }
    Ok(out)
}

const APPLE_EPOCH_OFFSET: i64 = 978_307_200;

fn days_from_civil(mut year: i64, month: u32, day: u32) -> i64 {
    if month <= 2 {
        year -= 1;
    }
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = i64::from((month + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month as u32, day as u32)
}

fn parse_iso8601_date(text: &str) -> Result<f64, PlistError> {
    if text.len() < 20 {
        return Err(PlistError::malformed("invalid XML date"));
    }
    let bytes = text.as_bytes();
    let parse = |start: usize, end: usize| -> Result<i64, PlistError> {
        text.get(start..end)
            .and_then(|part| part.parse::<i64>().ok())
            .ok_or_else(|| PlistError::malformed("invalid XML date"))
    };
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return Err(PlistError::malformed("invalid XML date"));
    }
    let year = parse(0, 4)?;
    let month = parse(5, 7)? as u32;
    let day = parse(8, 10)? as u32;
    let hour = parse(11, 13)?;
    let minute = parse(14, 16)?;
    let second = parse(17, 19)?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(PlistError::malformed("invalid XML date"));
    }
    let mut remainder = &text[19..];
    let mut fraction = 0.0f64;
    if let Some(rest) = remainder.strip_prefix('.') {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if digits == 0 {
            return Err(PlistError::malformed("invalid XML date fraction"));
        }
        let scale = 10f64.powi(digits as i32);
        fraction = rest[..digits]
            .parse::<f64>()
            .map_err(|_| PlistError::malformed("invalid XML date fraction"))?
            / scale;
        remainder = &rest[digits..];
    }
    let offset_seconds = if let Some(rest) = remainder.strip_prefix('Z').or_else(|| remainder.strip_prefix('z')) {
        if !rest.is_empty() {
            return Err(PlistError::malformed("invalid XML date timezone"));
        }
        0i64
    } else if remainder.starts_with('+') || remainder.starts_with('-') {
        let sign = if remainder.starts_with('-') { -1i64 } else { 1i64 };
        let zone = &remainder[1..];
        if zone.len() != 5 || zone.as_bytes()[2] != b':' {
            return Err(PlistError::malformed("invalid XML date timezone"));
        }
        let hours = zone[..2]
            .parse::<i64>()
            .map_err(|_| PlistError::malformed("invalid XML date timezone"))?;
        let minutes = zone[3..]
            .parse::<i64>()
            .map_err(|_| PlistError::malformed("invalid XML date timezone"))?;
        sign * (hours * 3600 + minutes * 60)
    } else {
        return Err(PlistError::malformed("invalid XML date timezone"));
    };
    let days = days_from_civil(year, month, day);
    let unix_seconds =
        days * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds;
    Ok((unix_seconds - APPLE_EPOCH_OFFSET) as f64 + fraction)
}

fn format_iso8601_date(value: f64) -> Result<String, PlistError> {
    if !value.is_finite() {
        return Err(PlistError::malformed("invalid property list date"));
    }
    let total = value.floor();
    if total.abs() > 1.0e14 {
        return Err(PlistError::malformed("property list date out of range"));
    }
    let unix_seconds = total as i64 + APPLE_EPOCH_OFFSET;
    let days = unix_seconds.div_euclid(86_400);
    let seconds_of_day = unix_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3600;
    let minute = (seconds_of_day % 3600) / 60;
    let second = seconds_of_day % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}
