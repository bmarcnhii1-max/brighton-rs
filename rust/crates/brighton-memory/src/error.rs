use std::fmt;

/// Why a translation failed; typed so the iOS abort handler can map it to DFSR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslationFaultReason {
    /// first-level descriptor is invalid (bits[1:0] == 0b00 or 0b11)
    SectionTranslation,
    /// second-level descriptor is invalid (bits[1:0] == 0b00)
    PageTranslation,
    /// DACR domain field forbids any access
    DomainFault { is_page: bool },
    /// AP/XN permission check rejected this specific access type
    PermissionFault { is_page: bool },
}

/// Failures reading or writing iOS memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryAccessError {
    /// the address is outside any mapped region
    UnmappedAddress(u32),
    /// the access would read/write past the end of a mapped region
    OutOfBounds { address: u32, length: usize },
    /// the access width isn't naturally aligned for the address
    Misaligned { address: u32, width: usize },
    /// a data abort: the guest's abort handler runs for this one
    TranslationFault {
        virtual_address: u32,
        reason: TranslationFaultReason,
        is_write: bool,
    },
}

impl fmt::Display for MemoryAccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnmappedAddress(address) => write!(f, "unmapped address 0x{address:08x}"),
            Self::OutOfBounds { address, length } => {
                write!(f, "access of {length} bytes at 0x{address:08x} is out of bounds")
            }
            Self::Misaligned { address, width } => {
                write!(f, "{width}-byte access at 0x{address:08x} is misaligned")
            }
            Self::TranslationFault {
                virtual_address,
                is_write,
                ..
            } => write!(
                f,
                "translation fault at 0x{virtual_address:08x} ({})",
                if *is_write { "write" } else { "read" }
            ),
        }
    }
}

impl std::error::Error for MemoryAccessError {}
