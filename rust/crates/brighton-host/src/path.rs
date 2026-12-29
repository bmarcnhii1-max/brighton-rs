use std::path::Path;

use crate::error::HostError;
use crate::sys::windows::ERROR_NO_UNICODE_TRANSLATION;

/// Converts a host path to a NUL-terminated UTF-16 buffer for Win32.
///
/// Mirrors `brighton_windows_path`: the path is interpreted strictly as UTF-8
/// and invalid Unicode fails with `ERROR_NO_UNICODE_TRANSLATION`.
pub(crate) fn wide_path(path: &Path) -> Result<Vec<u16>, HostError> {
    let text = path
        .to_str()
        .ok_or(HostError::new(ERROR_NO_UNICODE_TRANSLATION))?;
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    Ok(wide)
}
