//! Memory bus abstractions ported from `engine/memory/*.swift`.

mod bus;
mod error;
mod flat;
mod mmio;
mod segmented;

pub use bus::{FastPathRegion, MemoryBus};
pub use error::{MemoryAccessError, TranslationFaultReason};
pub use flat::{FlatPhysicalMemory, ReservationError};
pub use mmio::{MMIODevice, MMIORegion};
pub use segmented::{SegmentedMemoryBus, SharedSegmentedMemoryBus};
