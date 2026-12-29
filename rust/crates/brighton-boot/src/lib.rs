//! Boot layer ported from `engine/boot/**`.

pub mod block_disk;
pub mod boot_args;
pub mod device;
pub mod guest_services;
pub mod kernel_bootstrap;
pub mod kernel_entries;
pub mod kernelcache_patcher;
pub mod macho_loader;
pub mod memory_layout;

pub use block_disk::{Abi, BlockDiskCpu, BlockDiskError, BrightonBlockDisk, Profile, Slot};
pub use boot_args::{BootArgsBuilder, BootVideoInfo};
pub use device::{BrightonDevice, ButtonPins, SoC, TouchPins};
pub use guest_services::{BrightonGuestServices, Firmware};
pub use kernel_bootstrap::{
    BootstrapError, KernelBootstrap, PreparationError, Prepared,
};
pub use kernel_entries::{KernelEntries, Launch};
pub use kernelcache_patcher::{skip_backlight_search, KernelcachePatcher};
pub use macho_loader::{LoadedKernelImage, MachOLoader, MachOLoaderError};
pub use memory_layout::{ConfigurationError, IOSMemoryLayout};
