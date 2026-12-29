//! Stopped-iOS disk editor commands, ported from
//! `engine/session/BrightonDiskRuntime.swift`.
//!
//! A disk job is a JSON object
//! `{"operations": [{"operation": "install_ipa", "path": "/abs/app.ipa"},
//!                  {"operation": "remove_app", "folder": "Name"},
//!                  {"operation": "put", "kind": "photo" | "inbox" | "file", "path": "/abs/file", "name": "file.jpg"},
//!                  {"operation": "set_option", "option": "status_bar_name", "enabled": true},
//!                  {"operation": "set_status_name", "name": "text"},
//!                  {"operation": "desktop_status_name"},
//!                  {"operation": "set_zone", "zone": "Europe/Moscow", "offset": 10800}]}`.
//! Every edit is written together or not at all.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use brighton_firmware::disk_editor::{
    BrightonDiskEditor, DiskEditorError, Failure, Kind, OptionKind,
};
use brighton_firmware::hfs::HFSPlusError;

/// The largest JSON disk job accepted by the runtime interface.
pub const BRIGHTON_DISK_JOB_LIMIT: usize = 256 << 10;
const OPERATION_LIMIT: usize = 64;
const CRASH_DIRECTORY: &str = "/private/var/mobile/Library/Logs/CrashReporter";
const CRASH_LOG_COUNT: usize = 6;
const CRASH_LOG_BYTES: usize = 12 << 10;

/// Errors from the disk command helpers.
#[derive(Debug)]
pub enum DiskRuntimeError {
    Unsupported(String),
    Hfs(HFSPlusError),
    Editor(DiskEditorError),
    Io(std::io::Error),
    Json(String),
}

impl fmt::Display for DiskRuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(message) => write!(formatter, "{message}"),
            Self::Hfs(error) => write!(formatter, "{error}"),
            Self::Editor(error) => write!(formatter, "{error}"),
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Json(message) => write!(formatter, "the disk job is not valid json: {message}"),
        }
    }
}

impl std::error::Error for DiskRuntimeError {}

impl From<HFSPlusError> for DiskRuntimeError {
    fn from(error: HFSPlusError) -> Self {
        Self::Hfs(error)
    }
}

impl From<DiskEditorError> for DiskRuntimeError {
    fn from(error: DiskEditorError) -> Self {
        Self::Editor(error)
    }
}

impl From<std::io::Error> for DiskRuntimeError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

fn hfs_unsupported<T>(message: impl Into<String>) -> Result<T, DiskRuntimeError> {
    Err(HFSPlusError::unsupported(message).into())
}

/// One crash log read from the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashLog {
    pub name: String,
    pub bytes: usize,
    pub text: String,
}

pub struct BrightonDiskCommands;

impl BrightonDiskCommands {
    /// JSON for `brighton_disk_apps`, with the icons written to `icons`.
    pub fn apps(disk: &Path, icons: &Path) -> Result<String, DiskRuntimeError> {
        let mut editor = BrightonDiskEditor::new(disk)?;
        fs::create_dir_all(icons)?;
        let apps = editor.apps(true)?;
        let mut entries: Vec<Json> = Vec::new();
        for (index, app) in apps.into_iter().enumerate() {
            let mut entry = BTreeMap::new();
            entry.insert("folder".to_owned(), Json::String(app.folder));
            entry.insert("name".to_owned(), Json::String(app.name));
            entry.insert("id".to_owned(), Json::String(app.bundle_identifier));
            entry.insert("version".to_owned(), Json::String(app.version));
            entry.insert("protected".to_owned(), Json::Bool(app.is_protected));
            if let Some(icon) = app.icon {
                let name = format!("icon-{index}.png");
                write_atomic(&icons.join(&name), &icon)?;
                entry.insert("icon".to_owned(), Json::String(name));
            }
            entries.push(Json::Object(entry));
        }
        let (names, logs) = Self::crash_logs(&mut editor);
        let mut report = BTreeMap::new();
        report.insert("apps".to_owned(), Json::Array(entries));
        report.insert("free".to_owned(), Json::Number(editor.free_bytes().to_string()));
        report.insert(
            "status_bar_name".to_owned(),
            Json::Bool(editor.is_enabled(OptionKind::StatusBarName)?),
        );
        report.insert(
            "status_bar_name_available".to_owned(),
            Json::Bool(editor.is_available(OptionKind::StatusBarName)?),
        );
        report.insert(
            "status_bar_text_available".to_owned(),
            Json::Bool(editor.carrier_name_available()?),
        );
        report.insert(
            "status_bar_text".to_owned(),
            Json::String(editor.carrier_name()?.unwrap_or_default()),
        );
        report.insert(
            "crash_names".to_owned(),
            Json::Array(names.into_iter().map(Json::String).collect()),
        );
        report.insert(
            "crash_logs".to_owned(),
            Json::Array(
                logs.into_iter()
                    .map(|log| {
                        let mut object = BTreeMap::new();
                        object.insert("name".to_owned(), Json::String(log.name));
                        // Swift's report writes this field as a string.
                        object.insert("bytes".to_owned(), Json::String(log.bytes.to_string()));
                        object.insert("text".to_owned(), Json::String(log.text));
                        Json::Object(object)
                    })
                    .collect(),
            ),
        );
        Ok(Json::Object(report).to_string())
    }

    /// What ReportCrash left on the disk: every file name, and the text of the
    /// newest few, cut to a size a report can hold.
    pub fn crash_logs(editor: &mut BrightonDiskEditor) -> (Vec<String>, Vec<CrashLog>) {
        if !editor.exists(CRASH_DIRECTORY) {
            return (Vec::new(), Vec::new());
        }
        let Ok(names) = editor.children(CRASH_DIRECTORY) else {
            return (Vec::new(), Vec::new());
        };
        let ordered = Self::newest_first(&names);
        let mut logs = Vec::new();
        for name in &ordered {
            if logs.len() >= CRASH_LOG_COUNT {
                break;
            }
            let Ok(bytes) = editor.read(&format!("{CRASH_DIRECTORY}/{name}")) else {
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            logs.push(CrashLog {
                name: name.clone(),
                bytes: bytes.len(),
                text: String::from_utf8_lossy(&bytes[..bytes.len().min(CRASH_LOG_BYTES)])
                    .into_owned(),
            });
        }
        let shown = ordered
            .into_iter()
            .take(80)
            .collect::<Vec<_>>();
        (shown, logs)
    }

    /// The names carry the time of the crash as `yyyy-mm-dd-hhmmss`, newest
    /// first, a name without one last.
    pub fn newest_first(names: &[String]) -> Vec<String> {
        fn stamp(name: &str) -> String {
            let bytes = name.as_bytes();
            if bytes.len() < 17 {
                return String::new();
            }
            for start in 0..=bytes.len() - 17 {
                let part = &bytes[start..start + 17];
                let valid = part[0..4].iter().all(u8::is_ascii_digit)
                    && part[4] == b'-'
                    && part[5..7].iter().all(u8::is_ascii_digit)
                    && part[7] == b'-'
                    && part[8..10].iter().all(u8::is_ascii_digit)
                    && part[10] == b'-'
                    && part[11..17].iter().all(u8::is_ascii_digit);
                if valid {
                    return String::from_utf8_lossy(part).into_owned();
                }
            }
            String::new()
        }
        let mut sorted = names.to_vec();
        sorted.sort_by(|left, right| {
            let left_key = (stamp(left), left.clone());
            let right_key = (stamp(right), right.clone());
            right_key.cmp(&left_key)
        });
        sorted
    }

    /// Applies a JSON disk job atomically through the disk editor.
    pub fn apply(disk: &Path, job: &[u8]) -> Result<(), DiskRuntimeError> {
        let parsed = Json::parse(job).map_err(DiskRuntimeError::Json)?;
        let Json::Object(object) = parsed else {
            return hfs_unsupported(format!(
                "the disk job is not a list of at most {OPERATION_LIMIT} operations"
            ));
        };
        let Some(Json::Array(operations)) = object.get("operations") else {
            return hfs_unsupported(format!(
                "the disk job is not a list of at most {OPERATION_LIMIT} operations"
            ));
        };
        if operations.len() > OPERATION_LIMIT {
            return hfs_unsupported(format!(
                "the disk job is not a list of at most {OPERATION_LIMIT} operations"
            ));
        }
        let staging = std::env::temp_dir().join(format!("brighton-disk-{}", unique_id()));
        let _cleanup = DirectoryCleanup(staging.clone());

        fn text(operation: &BTreeMap<String, Json>, key: &str) -> Result<String, DiskRuntimeError> {
            let Some(Json::String(value)) = operation.get(key) else {
                return hfs_unsupported(format!("operation field {key} is missing"));
            };
            if value.is_empty() || value.len() > 4096 {
                return hfs_unsupported(format!("operation field {key} is missing"));
            }
            Ok(value.clone())
        }

        fn file(operation: &BTreeMap<String, Json>) -> Result<PathBuf, DiskRuntimeError> {
            let path = text(operation, "path")?;
            if !path.starts_with('/') {
                return hfs_unsupported("operation path must be absolute");
            }
            Ok(PathBuf::from(path))
        }

        // Validate the whole job's shape before opening (or changing) the disk.
        for operation in operations {
            let Json::Object(operation) = operation else {
                return hfs_unsupported(format!(
                    "the disk job is not a list of at most {OPERATION_LIMIT} operations"
                ));
            };
            match text(operation, "operation")?.as_str() {
                "install_ipa" => {
                    file(operation)?;
                }
                "remove_app" => {
                    text(operation, "folder")?;
                }
                "put" => {
                    match text(operation, "kind")?.as_str() {
                        "photo" | "inbox" | "file" => {}
                        _ => return hfs_unsupported("unknown file kind"),
                    }
                    file(operation)?;
                }
                "set_option" => {
                    match text(operation, "option")?.as_str() {
                        "status_bar_name" => {}
                        _ => return hfs_unsupported("unknown disk option"),
                    }
                    if !matches!(operation.get("enabled"), Some(Json::Bool(_))) {
                        return hfs_unsupported("unknown disk option");
                    }
                }
                "desktop_status_name" => {}
                "set_status_name" => {
                    if !matches!(operation.get("name"), Some(Json::String(_))) {
                        return hfs_unsupported("operation field name is missing");
                    }
                }
                "set_zone" => {
                    text(operation, "zone")?;
                }
                _ => return hfs_unsupported("unknown disk operation"),
            }
        }

        let mut editor = BrightonDiskEditor::new(disk)?;

        let mut ipas: Vec<PathBuf> = Vec::new();
        for operation in operations {
            let Json::Object(operation) = operation else {
                return hfs_unsupported(format!(
                    "the disk job is not a list of at most {OPERATION_LIMIT} operations"
                ));
            };
            match text(operation, "operation")?.as_str() {
                "install_ipa" => ipas.push(file(operation)?),
                "remove_app" => editor.remove_app(&text(operation, "folder")?)?,
                "put" => {
                    let kind = match text(operation, "kind")?.as_str() {
                        "photo" => Kind::Photo,
                        "inbox" => Kind::Inbox,
                        "file" => Kind::File,
                        _ => return hfs_unsupported("unknown file kind"),
                    };
                    let source = file(operation)?;
                    let name = match operation.get("name") {
                        Some(Json::String(name)) => name.clone(),
                        _ => source
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    };
                    editor.put(&source, kind, &name)?;
                }
                "set_option" => {
                    let option = match text(operation, "option")?.as_str() {
                        "status_bar_name" => OptionKind::StatusBarName,
                        _ => return hfs_unsupported("unknown disk option"),
                    };
                    let Some(Json::Bool(enabled)) = operation.get("enabled") else {
                        return hfs_unsupported("unknown disk option");
                    };
                    editor.set(option, *enabled)?;
                }
                "desktop_status_name" => editor.apply_desktop_status_bar_name()?,
                "set_status_name" => {
                    let Some(Json::String(name)) = operation.get("name") else {
                        return hfs_unsupported("operation field name is missing");
                    };
                    editor.set_status_name(name)?;
                }
                "set_zone" => {
                    let zone = text(operation, "zone")?;
                    let offset = operation.get("offset").and_then(Json::as_i64);
                    editor.set_time_zone(&zone, offset)?;
                }
                _ => return hfs_unsupported("unknown disk operation"),
            }
        }
        if !ipas.is_empty() {
            editor.install_ipas(&ipas, &staging)?;
        }
        editor.commit()?;
        Ok(())
    }
}

struct DirectoryCleanup(PathBuf);

impl Drop for DirectoryCleanup {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:x}{:x}{:x}", std::process::id(), nanos, counter)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    let temporary = path.with_file_name(format!(
        ".{}-{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "brighton".to_owned()),
        unique_id()
    ));
    fs::write(&temporary, bytes)?;
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(error)
        }
    }
}

/// Minimal JSON value used to parse disk jobs and serialize the apps report.
#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

impl Json {
    fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Number(text) => {
                if let Ok(value) = text.parse::<i64>() {
                    Some(value)
                } else {
                    text.parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                        .map(|value| value as i64)
                }
            }
            Self::Bool(value) => Some(i64::from(*value)),
            _ => None,
        }
    }

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let mut parser = Parser { bytes, index: 0 };
        let value = parser.value()?;
        parser.whitespace();
        if parser.index != bytes.len() {
            return Err("trailing characters".to_owned());
        }
        Ok(value)
    }

    fn to_string(&self) -> String {
        let mut output = String::new();
        self.write(&mut output);
        output
    }

    fn write(&self, output: &mut String) {
        match self {
            Self::Null => output.push_str("null"),
            Self::Bool(true) => output.push_str("true"),
            Self::Bool(false) => output.push_str("false"),
            Self::Number(text) => output.push_str(text),
            Self::String(text) => write_json_string(text, output),
            Self::Array(values) => {
                output.push('[');
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        output.push(',');
                    }
                    value.write(output);
                }
                output.push(']');
            }
            Self::Object(values) => {
                output.push('{');
                for (index, (key, value)) in values.iter().enumerate() {
                    if index > 0 {
                        output.push(',');
                    }
                    write_json_string(key, output);
                    output.push(':');
                    value.write(output);
                }
                output.push('}');
            }
        }
    }
}

fn write_json_string(value: &str, output: &mut String) {
    output.push('"');
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{08}' => output.push_str("\\b"),
            '\u{0c}' => output.push_str("\\f"),
            character if (character as u32) < 0x20 => {
                output.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => output.push(character),
        }
    }
    output.push('"');
}

struct Parser<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl Parser<'_> {
    fn whitespace(&mut self) {
        while matches!(self.bytes.get(self.index), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.index += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.index).copied()
    }

    fn value(&mut self) -> Result<Json, String> {
        self.whitespace();
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b't') => self.literal(b"true", Json::Bool(true)),
            Some(b'f') => self.literal(b"false", Json::Bool(false)),
            Some(b'n') => self.literal(b"null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err("unexpected json value".to_owned()),
        }
    }

    fn literal(&mut self, word: &[u8], value: Json) -> Result<Json, String> {
        if self.bytes[self.index..].starts_with(word) {
            self.index += word.len();
            Ok(value)
        } else {
            Err("invalid json literal".to_owned())
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.index;
        if self.peek() == Some(b'-') {
            self.index += 1;
        }
        let digits_start = self.index;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.index += 1;
        }
        if self.index == digits_start {
            return Err("invalid json number".to_owned());
        }
        if self.peek() == Some(b'.') {
            self.index += 1;
            let fraction = self.index;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.index += 1;
            }
            if self.index == fraction {
                return Err("invalid json number".to_owned());
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.index += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.index += 1;
            }
            let exponent = self.index;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.index += 1;
            }
            if self.index == exponent {
                return Err("invalid json number".to_owned());
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.index])
            .map_err(|_| "invalid json number".to_owned())?;
        Ok(Json::Number(text.to_owned()))
    }

    fn string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err("expected json string".to_owned());
        }
        self.index += 1;
        let mut output = String::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err("unterminated json string".to_owned());
            };
            self.index += 1;
            match byte {
                b'"' => return Ok(output),
                b'\\' => {
                    let Some(escape) = self.peek() else {
                        return Err("unterminated json escape".to_owned());
                    };
                    self.index += 1;
                    match escape {
                        b'"' => output.push('"'),
                        b'\\' => output.push('\\'),
                        b'/' => output.push('/'),
                        b'b' => output.push('\u{08}'),
                        b'f' => output.push('\u{0c}'),
                        b'n' => output.push('\n'),
                        b'r' => output.push('\r'),
                        b't' => output.push('\t'),
                        b'u' => {
                            let first = self.hex4()?;
                            let scalar = if (0xD800..=0xDBFF).contains(&first) {
                                if self.peek() != Some(b'\\')
                                    || self.bytes.get(self.index + 1) != Some(&b'u')
                                {
                                    return Err("invalid json surrogate".to_owned());
                                }
                                self.index += 2;
                                let second = self.hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&second) {
                                    return Err("invalid json surrogate".to_owned());
                                }
                                0x10000
                                    + ((first - 0xD800) << 10)
                                    + (second - 0xDC00)
                            } else {
                                first
                            };
                            let character = char::from_u32(scalar)
                                .ok_or_else(|| "invalid json surrogate".to_owned())?;
                            output.push(character);
                        }
                        _ => return Err("invalid json escape".to_owned()),
                    }
                }
                byte if byte < 0x20 => return Err("control character in json string".to_owned()),
                byte if byte < 0x80 => output.push(byte as char),
                _ => {
                    // Walk back over the complete UTF-8 sequence and copy it.
                    let start = self.index - 1;
                    let length = if byte & 0xE0 == 0xC0 {
                        2
                    } else if byte & 0xF0 == 0xE0 {
                        3
                    } else if byte & 0xF8 == 0xF0 {
                        4
                    } else {
                        return Err("invalid utf-8 in json string".to_owned());
                    };
                    if start + length > self.bytes.len() {
                        return Err("invalid utf-8 in json string".to_owned());
                    }
                    let text = std::str::from_utf8(&self.bytes[start..start + length])
                        .map_err(|_| "invalid utf-8 in json string".to_owned())?;
                    output.push_str(text);
                    self.index = start + length;
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        if self.index + 4 > self.bytes.len() {
            return Err("failed to parse json unicode escape".to_owned());
        }
        let text = std::str::from_utf8(&self.bytes[self.index..self.index + 4])
            .map_err(|_| "failed to parse json unicode escape".to_owned())?;
        let value = u32::from_str_radix(text, 16)
            .map_err(|_| "failed to parse json unicode escape".to_owned())?;
        self.index += 4;
        Ok(value)
    }

    fn array(&mut self) -> Result<Json, String> {
        self.index += 1;
        let mut values = Vec::new();
        self.whitespace();
        if self.peek() == Some(b']') {
            self.index += 1;
            return Ok(Json::Array(values));
        }
        loop {
            values.push(self.value()?);
            self.whitespace();
            match self.peek() {
                Some(b',') => self.index += 1,
                Some(b']') => {
                    self.index += 1;
                    return Ok(Json::Array(values));
                }
                _ => return Err("expected json array separator".to_owned()),
            }
        }
    }

    fn object(&mut self) -> Result<Json, String> {
        self.index += 1;
        let mut values = BTreeMap::new();
        self.whitespace();
        if self.peek() == Some(b'}') {
            self.index += 1;
            return Ok(Json::Object(values));
        }
        loop {
            self.whitespace();
            let key = self.string()?;
            self.whitespace();
            if self.peek() != Some(b':') {
                return Err("expected json colon".to_owned());
            }
            self.index += 1;
            let value = self.value()?;
            values.insert(key, value);
            self.whitespace();
            match self.peek() {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    return Ok(Json::Object(values));
                }
                _ => return Err("expected json object separator".to_owned()),
            }
        }
    }
}

/// Errors from `BrightonDiskEditor::new` that are a disk-format failure can
/// be inspected by callers such as the runtime's keybag check.
pub fn editor_is_not_hfs(error: &DiskEditorError) -> bool {
    matches!(error, DiskEditorError::Failure(Failure::NotHFSPlus))
}

// Silence an unused import warning if Failure is only used by the predicate.
#[allow(dead_code)]
fn _failure_marker(_: Failure) {}
