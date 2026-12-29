use std::fmt;

/// Everything that can go wrong while reading an IPSW, translated into
/// language a non-technical user can act on (Swift `FirmwareParsingError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirmwareParsingError {
    NotAZipArchive,
    MissingEntry { name: String },
    CorruptPropertyList { entry_name: String, detail: String },
    UnreadableFile(String),
    UnsupportedZipFeature(String),
}

impl FirmwareParsingError {
    /// Short, plain-language explanation (Swift `FriendlyError.userMessage`).
    pub fn user_message(&self) -> &'static str {
        match self {
            Self::NotAZipArchive => "This file doesn't look like a valid IPSW.",
            Self::MissingEntry { .. } => {
                "This file is missing data Brighton needs to read it as firmware."
            }
            Self::CorruptPropertyList { .. } => {
                "Brighton couldn't read this firmware's build information."
            }
            Self::UnreadableFile(_) => "Brighton couldn't read this file.",
            Self::UnsupportedZipFeature(_) => {
                "This firmware uses a format Brighton doesn't support yet."
            }
        }
    }

    /// Technical detail shown only behind "Details".
    pub fn developer_detail(&self) -> String {
        match self {
            Self::NotAZipArchive => "No valid End Of Central Directory record found.".into(),
            Self::MissingEntry { name } => format!("Archive does not contain \"{name}\"."),
            Self::CorruptPropertyList { entry_name, detail } => {
                format!("Failed to decode {entry_name} as a property list: {detail}")
            }
            Self::UnreadableFile(detail) => detail.clone(),
            Self::UnsupportedZipFeature(detail) => detail.clone(),
        }
    }
}

impl fmt::Display for FirmwareParsingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.user_message(), self.developer_detail())
    }
}

impl std::error::Error for FirmwareParsingError {}
