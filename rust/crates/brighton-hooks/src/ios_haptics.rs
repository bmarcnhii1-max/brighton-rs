//! Haptic vibration pattern decoding and hooks, ported from
//! `BrightonIOSHaptics.swift`.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use crate::context::{Access, HookContext};

/// Invalid vibration property list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VibrationError;

impl fmt::Display for VibrationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("property list corrupt")
    }
}

impl std::error::Error for VibrationError {}

fn corrupt<T>() -> Result<T, VibrationError> {
    Err(VibrationError)
}

/// Haptic vibration pattern: parallel duration (ms) and amplitude (0..=255)
/// arrays.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BrightonVibration {
    pub durations: Vec<u32>,
    pub amplitudes: Vec<u32>,
}

impl BrightonVibration {
    pub fn new(durations: Vec<u32>, amplitudes: Vec<u32>) -> Self {
        Self {
            durations,
            amplitudes,
        }
    }

    pub fn pulse() -> Self {
        Self {
            durations: vec![500],
            amplitudes: vec![255],
        }
    }

    pub fn cancel() -> Self {
        Self {
            durations: Vec::new(),
            amplitudes: Vec::new(),
        }
    }

    /// iOS 6 sends `VibePattern` as alternating boolean and millisecond entries.
    pub fn decode(data: &[u8]) -> Result<Self, VibrationError> {
        if data.is_empty() || data.len() > 65536 {
            return corrupt();
        }
        let value = parse_property_list(data)?;
        let PlistValue::Dictionary(dictionary) = value else {
            return corrupt();
        };
        let Some(PlistValue::Array(pattern)) = dictionary_value(&dictionary, "VibePattern") else {
            return corrupt();
        };
        if pattern.is_empty() || pattern.len() > 64 || pattern.len() % 2 != 0 {
            return corrupt();
        }
        let mut amplitude: u32 = 255;
        if let Some(intensity) = dictionary_value(&dictionary, "Intensity") {
            let Some(number) = numeric_value(intensity) else {
                return corrupt();
            };
            if !number.is_finite() || !(0.0..=1.0).contains(&number) {
                return corrupt();
            }
            amplitude = (number * 255.0).round() as u32;
        }
        let mut durations = Vec::new();
        let mut amplitudes = Vec::new();
        let mut total: u32 = 0;
        for pair in pattern.chunks_exact(2) {
            let PlistValue::Bool(enabled) = pair[0] else {
                return corrupt();
            };
            let Some(duration) = numeric_value(&pair[1]) else {
                return corrupt();
            };
            if !duration.is_finite()
                || duration.round() != duration
                || duration < 0.0
                || duration > f64::from(10000 - total)
            {
                return corrupt();
            }
            let milliseconds = duration as u32;
            total += milliseconds;
            if milliseconds != 0 {
                durations.push(milliseconds);
                amplitudes.push(if enabled { amplitude } else { 0 });
            }
        }
        if total == 0 {
            return corrupt();
        }
        Ok(Self {
            durations,
            amplitudes,
        })
    }
}

fn numeric_value(value: &PlistValue) -> Option<f64> {
    match value {
        PlistValue::Integer(integer) => Some(*integer as f64),
        PlistValue::Real(real) if real.is_finite() => Some(*real),
        _ => None,
    }
}

fn dictionary_value<'a>(
    dictionary: &'a [(String, PlistValue)],
    key: &str,
) -> Option<&'a PlistValue> {
    dictionary
        .iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

pub struct BrightonIOSHaptics;

impl BrightonIOSHaptics {
    pub const PLAY_ADDRESS: u32 = 0x30BD_4158;
    pub const STOP_ADDRESS: u32 = 0x30BD_486C;
    pub const PLAY_SIGNATURE: [u8; 16] = [
        0xF0, 0xB5, 0x03, 0xAF, 0x2D, 0xE9, 0x00, 0x0D, 0xAD, 0xF1, 0x40, 0x04, 0x24, 0xF0,
        0x0F, 0x04,
    ];

    pub fn install<E, F>(
        ctx: &mut HookContext,
        slide: u32,
        emit: E,
        report: F,
    ) where
        E: FnMut(BrightonVibration) + 'static,
        F: FnMut(&str) + 'static,
    {
        let emit: Rc<RefCell<Box<dyn FnMut(BrightonVibration)>>> =
            Rc::new(RefCell::new(Box::new(emit)));
        let report: Rc<RefCell<Box<dyn FnMut(&str)>>> =
            Rc::new(RefCell::new(Box::new(report)));
        let functions: [(u32, bool); 2] = [
            (Self::PLAY_ADDRESS, true),
            (Self::STOP_ADDRESS, false),
        ];
        for (unslid, is_play) in functions {
            let address = unslid.wrapping_add(slide);
            let signature = Self::PLAY_SIGNATURE;
            let emit = emit.clone();
            let report = report.clone();
            ctx.install_native(address, move |ctx| {
                if !ctx.cpsr.thumb_state() {
                    return false;
                }
                ctx.memory_begin();
                let Some(found) =
                    ctx.bytes_access(address, signature.len(), Access::Execute)
                else {
                    return false;
                };
                if found != signature {
                    ctx.remove_native(address);
                    (report.borrow_mut())(&format!(
                        "ios vibration hook rejected at {address:08x}: code differs from 10B500"
                    ));
                    return false;
                }
                if is_play {
                    let vibrate = ctx.registers[0] == 4095;
                    let data_address = ctx.registers[2];
                    let length = ctx.registers[3];
                    if data_address != 0 && length != 0 {
                        if length > 65536 {
                            (report.borrow_mut())(
                                "ios vibration property list is unreadable or too large",
                            );
                            return false;
                        }
                        let Some(bytes) =
                            ctx.bytes_access(data_address, length as usize, Access::Read)
                        else {
                            (report.borrow_mut())(
                                "ios vibration property list is unreadable or too large",
                            );
                            return false;
                        };
                        match BrightonVibration::decode(&bytes) {
                            Ok(vibration) => (emit.borrow_mut())(vibration),
                            Err(error) => (report.borrow_mut())(&format!(
                                "ios vibration property list rejected: {error}"
                            )),
                        }
                    } else if vibrate {
                        (emit.borrow_mut())(BrightonVibration::pulse());
                    }
                    // Sound playback and completion delivery remain owned by iOS.
                    false
                } else {
                    if ctx.registers[0] != 4095 {
                        return false;
                    }
                    (emit.borrow_mut())(BrightonVibration::cancel());
                    false
                }
            });
        }
    }
}

// ---- property list parsing ---------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum PlistValue {
    Null,
    Bool(bool),
    Integer(i64),
    Real(f64),
    String(String),
    Data(Vec<u8>),
    Array(Vec<PlistValue>),
    Dictionary(Vec<(String, PlistValue)>),
}

fn parse_property_list(data: &[u8]) -> Result<PlistValue, VibrationError> {
    if data.starts_with(b"bplist00") {
        parse_binary_plist(data)
    } else if data.iter().copied().skip_while(|byte| byte.is_ascii_whitespace()).next()
        == Some(b'<')
    {
        parse_xml_plist(data)
    } else {
        corrupt()
    }
}

fn be_uint(data: &[u8], at: usize, len: usize) -> Result<u64, VibrationError> {
    if len == 0 || len > 8 || at.checked_add(len).is_none_or(|end| end > data.len()) {
        return corrupt();
    }
    let mut value = 0u64;
    for &byte in &data[at..at + len] {
        value = (value << 8) | u64::from(byte);
    }
    Ok(value)
}

struct BinaryPlist<'a> {
    data: &'a [u8],
    offsets: Vec<usize>,
    ref_size: usize,
}

fn parse_binary_plist(data: &[u8]) -> Result<PlistValue, VibrationError> {
    if data.len() < 40 {
        return corrupt();
    }
    let trailer = data.len() - 32;
    let offset_size = data[trailer + 6] as usize;
    let ref_size = data[trailer + 7] as usize;
    let num_objects = be_uint(data, trailer + 8, 8)? as usize;
    let top_object = be_uint(data, trailer + 16, 8)? as usize;
    let table_offset = be_uint(data, trailer + 24, 8)? as usize;
    if !(1..=8).contains(&offset_size)
        || !(1..=8).contains(&ref_size)
        || num_objects == 0
        || num_objects > 1_000_000
        || top_object >= num_objects
    {
        return corrupt();
    }
    let table_bytes = num_objects
        .checked_mul(offset_size)
        .ok_or(VibrationError)?;
    if table_offset
        .checked_add(table_bytes)
        .is_none_or(|end| end > trailer)
    {
        return corrupt();
    }
    let mut offsets = Vec::with_capacity(num_objects);
    for index in 0..num_objects {
        let offset =
            be_uint(data, table_offset + index * offset_size, offset_size)? as usize;
        if offset >= data.len() {
            return corrupt();
        }
        offsets.push(offset);
    }
    let parser = BinaryPlist {
        data,
        offsets,
        ref_size,
    };
    parser.object(top_object, 0)
}

impl BinaryPlist<'_> {
    fn object(&self, index: usize, depth: usize) -> Result<PlistValue, VibrationError> {
        if depth > 128 || index >= self.offsets.len() {
            return corrupt();
        }
        self.at(self.offsets[index], depth)
    }

    fn reference(&self, at: usize) -> Result<(usize, usize), VibrationError> {
        let index = be_uint(self.data, at, self.ref_size)? as usize;
        let next = at.checked_add(self.ref_size).ok_or(VibrationError)?;
        if index >= self.offsets.len() {
            return corrupt();
        }
        Ok((index, next))
    }

    /// Returns `(count, position after marker)`.
    fn length(&self, at: usize, low: u8) -> Result<(usize, usize), VibrationError> {
        if low != 0x0F {
            return Ok((low as usize, at));
        }
        let marker = *self.data.get(at).ok_or(VibrationError)?;
        if marker & 0xF0 != 0x10 {
            return corrupt();
        }
        let low = marker & 0x0F;
        if low > 4 {
            return corrupt();
        }
        let byte_count = 1usize << low;
        let count = be_uint(self.data, at + 1, byte_count)?;
        if count > self.data.len() as u64 {
            return corrupt();
        }
        Ok((count as usize, at + 1 + byte_count))
    }

    fn at(&self, position: usize, depth: usize) -> Result<PlistValue, VibrationError> {
        let marker = *self.data.get(position).ok_or(VibrationError)?;
        let high = marker & 0xF0;
        let low = marker & 0x0F;
        match high {
            0x00 => match low {
                0x00 => Ok(PlistValue::Null),
                0x08 => Ok(PlistValue::Bool(false)),
                0x09 => Ok(PlistValue::Bool(true)),
                _ => corrupt(),
            },
            0x10 => {
                if low > 4 {
                    return corrupt();
                }
                let byte_count = 1usize << low;
                let raw = be_uint(self.data, position + 1, byte_count)?;
                let signed = if byte_count < 8
                    && raw & (1u64 << (byte_count * 8 - 1)) != 0
                {
                    (raw | (u64::MAX << (byte_count * 8))) as i64
                } else {
                    raw as i64
                };
                Ok(PlistValue::Integer(signed))
            }
            0x20 => {
                let byte_count = 1usize << low;
                match byte_count {
                    4 => {
                        let raw = be_uint(self.data, position + 1, 4)? as u32;
                        Ok(PlistValue::Real(f64::from(f32::from_bits(raw))))
                    }
                    8 => {
                        let raw = be_uint(self.data, position + 1, 8)?;
                        Ok(PlistValue::Real(f64::from_bits(raw)))
                    }
                    _ => corrupt(),
                }
            }
            0x30 => {
                let raw = be_uint(self.data, position + 1, 8)?;
                Ok(PlistValue::Real(f64::from_bits(raw)))
            }
            0x40 => {
                let (count, start) = self.length(position + 1, low)?;
                let end = start.checked_add(count).ok_or(VibrationError)?;
                if end > self.data.len() {
                    return corrupt();
                }
                Ok(PlistValue::Data(self.data[start..end].to_vec()))
            }
            0x50 => {
                let (count, start) = self.length(position + 1, low)?;
                let end = start.checked_add(count).ok_or(VibrationError)?;
                if end > self.data.len() {
                    return corrupt();
                }
                Ok(PlistValue::String(
                    String::from_utf8_lossy(&self.data[start..end]).into_owned(),
                ))
            }
            0x60 => {
                let (count, start) = self.length(position + 1, low)?;
                let byte_count = count.checked_mul(2).ok_or(VibrationError)?;
                let end = start.checked_add(byte_count).ok_or(VibrationError)?;
                if end > self.data.len() {
                    return corrupt();
                }
                let units = self.data[start..end]
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
                Ok(PlistValue::String(String::from_utf16_lossy(
                    &units.collect::<Vec<_>>(),
                )))
            }
            0x80 => {
                let byte_count = (low as usize) + 1;
                let raw = be_uint(self.data, position + 1, byte_count)?;
                Ok(PlistValue::Integer(raw as i64))
            }
            0xA0 | 0xC0 => {
                let (count, mut cursor) = self.length(position + 1, low)?;
                let mut values = Vec::with_capacity(count.min(1024));
                for _ in 0..count {
                    let (index, next) = self.reference(cursor)?;
                    values.push(self.object(index, depth + 1)?);
                    cursor = next;
                }
                Ok(PlistValue::Array(values))
            }
            0xD0 => {
                let (count, mut cursor) = self.length(position + 1, low)?;
                let mut entries = Vec::with_capacity(count.min(1024));
                for _ in 0..count {
                    let (key_index, next) = self.reference(cursor)?;
                    let key = match self.object(key_index, depth + 1)? {
                        PlistValue::String(key) => key,
                        _ => return corrupt(),
                    };
                    let (value_index, next_value) = self.reference(next)?;
                    let value = self.object(value_index, depth + 1)?;
                    entries.push((key, value));
                    cursor = next_value;
                }
                Ok(PlistValue::Dictionary(entries))
            }
            _ => corrupt(),
        }
    }
}

// Minimal XML plist reader for the same subset (dict, array, key, true, false,
// integer, real, string, data). iOS normally sends binary plists but
// PropertyListSerialization in Swift accepts both.
fn parse_xml_plist(data: &[u8]) -> Result<PlistValue, VibrationError> {
    let text = std::str::from_utf8(data).map_err(|_| VibrationError)?;
    let mut scanner = XmlScanner {
        text,
        position: 0,
    };
    scanner.skip_prolog()?;
    let Some(tag) = scanner.next_tag()? else {
        return corrupt();
    };
    if tag.name != "plist" {
        return corrupt();
    }
    scanner.skip_whitespace();
    let Some(value) = scanner.value(0)? else {
        return corrupt();
    };
    Ok(value)
}

struct XmlScanner<'a> {
    text: &'a str,
    position: usize,
}

struct XmlTag<'a> {
    name: &'a str,
    closing: bool,
    self_closing: bool,
}

impl<'a> XmlScanner<'a> {
    fn skip_whitespace(&mut self) {
        while let Some(byte) = self.text.as_bytes().get(self.position) {
            if byte.is_ascii_whitespace() {
                self.position += 1;
            } else {
                break;
            }
        }
    }

    fn skip_prolog(&mut self) -> Result<(), VibrationError> {
        loop {
            self.skip_whitespace();
            if self.text[self.position..].starts_with("<?") {
                let Some(end) = self.text[self.position + 2..].find("?>") else {
                    return corrupt();
                };
                self.position += 2 + end + 2;
            } else if self.text[self.position..].starts_with("<!--") {
                let Some(end) = self.text[self.position + 4..].find("-->") else {
                    return corrupt();
                };
                self.position += 4 + end + 3;
            } else {
                return Ok(());
            }
        }
    }

    fn next_tag(&mut self) -> Result<Option<XmlTag<'a>>, VibrationError> {
        self.skip_whitespace();
        let bytes = self.text.as_bytes();
        if self.position >= bytes.len() {
            return Ok(None);
        }
        if bytes[self.position] != b'<' {
            return corrupt();
        }
        let start = self.position + 1;
        let Some(relative_end) = self.text[start..].find('>') else {
            return corrupt();
        };
        let end = start + relative_end;
        let mut content = self.text[start..end].trim();
        let closing = content.starts_with('/');
        if closing {
            content = content[1..].trim_start();
        }
        let self_closing = content.ends_with('/');
        if self_closing {
            content = content[..content.len() - 1].trim_end();
        }
        let name_end = content
            .find(|character: char| character.is_whitespace())
            .unwrap_or(content.len());
        let name = &content[..name_end];
        self.position = end + 1;
        Ok(Some(XmlTag {
            name,
            closing,
            self_closing,
        }))
    }

    fn skip_to_close(&mut self, name: &str) -> Result<(), VibrationError> {
        let mut depth = 1usize;
        while let Some(tag) = self.next_tag()? {
            if tag.name == name {
                if tag.closing {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                } else if !tag.self_closing {
                    depth += 1;
                }
            }
        }
        corrupt()
    }

    fn text_until_close(&mut self, name: &str) -> Result<String, VibrationError> {
        let start = self.position;
        let Some(relative_end) = self.text[start..].find(&format!("</{name}>")) else {
            return corrupt();
        };
        let end = start + relative_end;
        let raw = &self.text[start..end];
        let value = if raw.starts_with("<![CDATA[") && raw.ends_with("]]>") && raw.len() >= 12 {
            raw[9..raw.len() - 3].to_string()
        } else {
            raw.trim().to_string()
        };
        self.position = end + 2 + name.len() + 1;
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<Option<PlistValue>, VibrationError> {
        if depth > 128 {
            return corrupt();
        }
        let Some(tag) = self.next_tag()? else {
            return Ok(None);
        };
        if tag.closing {
            return corrupt();
        }
        self.tagged_value(tag, depth).map(Some)
    }

    fn tagged_value(
        &mut self,
        tag: XmlTag<'a>,
        depth: usize,
    ) -> Result<PlistValue, VibrationError> {
        if depth > 128 {
            return corrupt();
        }
        if tag.self_closing {
            return match tag.name {
                "true" => Ok(PlistValue::Bool(true)),
                "false" => Ok(PlistValue::Bool(false)),
                "string" => Ok(PlistValue::String(String::new())),
                "data" => Ok(PlistValue::Data(Vec::new())),
                "array" => Ok(PlistValue::Array(Vec::new())),
                "dict" => Ok(PlistValue::Dictionary(Vec::new())),
                _ => corrupt(),
            };
        }
        match tag.name {
            "true" | "false" => {
                self.skip_to_close(tag.name)?;
                Ok(PlistValue::Bool(tag.name == "true"))
            }
            "integer" => {
                let text = self.text_until_close("integer")?;
                let value = text.parse::<i64>().map_err(|_| VibrationError)?;
                Ok(PlistValue::Integer(value))
            }
            "real" => {
                let text = self.text_until_close("real")?;
                let value = text.parse::<f64>().map_err(|_| VibrationError)?;
                Ok(PlistValue::Real(value))
            }
            "string" => {
                let text = self.text_until_close("string")?;
                Ok(PlistValue::String(unescape_xml(&text)))
            }
            "data" => {
                let text = self.text_until_close("data")?;
                let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
                let decoded = decode_base64(&compact).ok_or(VibrationError)?;
                Ok(PlistValue::Data(decoded))
            }
            "array" => {
                let mut values = Vec::new();
                loop {
                    let Some(next) = self.next_tag()? else {
                        return corrupt();
                    };
                    if next.closing {
                        if next.name == "array" {
                            break;
                        }
                        return corrupt();
                    }
                    values.push(self.tagged_value(next, depth + 1)?);
                }
                Ok(PlistValue::Array(values))
            }
            "dict" => {
                let mut entries = Vec::new();
                loop {
                    let Some(next) = self.next_tag()? else {
                        return corrupt();
                    };
                    if next.closing {
                        if next.name == "dict" {
                            break;
                        }
                        return corrupt();
                    }
                    if next.name != "key" || next.self_closing {
                        return corrupt();
                    }
                    let key = unescape_xml(&self.text_until_close("key")?);
                    let Some(value) = self.value(depth + 1)? else {
                        return corrupt();
                    };
                    entries.push((key, value));
                }
                Ok(PlistValue::Dictionary(entries))
            }
            _ => corrupt(),
        }
    }
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = input.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut output = Vec::new();
    for chunk in bytes.chunks_exact(4) {
        let a = value(chunk[0])?;
        let b = value(chunk[1])?;
        let (c, c_pad) = if chunk[2] == b'=' {
            (0, true)
        } else {
            (value(chunk[2])?, false)
        };
        let (d, d_pad) = if chunk[3] == b'=' {
            (0, true)
        } else {
            (value(chunk[3])?, false)
        };
        output.push((a << 2) | (b >> 4));
        if !c_pad {
            output.push((b << 4) | (c >> 2));
            if !d_pad {
                output.push((c << 6) | d);
            }
        }
    }
    Some(output)
}
