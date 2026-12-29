//! Does what iBoot does before jumping to the kernel: fills in the device
//! tree properties the kernel can't boot without, backs the SoC's peripheral
//! windows, loads the kernel into DRAM at its physical address, and lays out
//! `boot_args`, the device tree and the `pram` region after it, all per
//! `IOSMemoryLayout`. Ported from `engine/boot/KernelBootstrap.swift`.
//!
//! Callers register any peripheral with real behavior on `bus` *before*
//! calling this: the plain-storage backing added here for every other
//! device-tree peripheral goes after it, and the bus hands each access to the
//! first region that accepts it.

use std::fmt;

use brighton_firmware::boot_logo::{self, BootLogoImage};
use brighton_firmware::{dt_map, dt_patch};
use brighton_memory::{
    FlatPhysicalMemory, MemoryAccessError, MemoryBus, SegmentedMemoryBus,
    SharedSegmentedMemoryBus,
};

/// Physical memory bus that can still accept plain-storage regions while the
/// kernel is being laid out.
pub trait BootstrapMemory: MemoryBus {
    fn add_region(&mut self, region: Box<dyn MemoryBus>);
}

impl BootstrapMemory for SegmentedMemoryBus {
    fn add_region(&mut self, region: Box<dyn MemoryBus>) {
        SegmentedMemoryBus::add_region(self, region);
    }
}

impl BootstrapMemory for SharedSegmentedMemoryBus {
    fn add_region(&mut self, region: Box<dyn MemoryBus>) {
        SharedSegmentedMemoryBus::add_region(self, region);
    }
}

use crate::boot_args::{BootArgsBuilder, BootVideoInfo};
use crate::device::{BrightonDevice, SoC};
use crate::kernelcache_patcher::KernelcachePatcher;
use crate::macho_loader::{MachOLoader, MachOLoaderError};
use crate::memory_layout::{ConfigurationError, IOSMemoryLayout};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationError {
    InvalidDeviceTree,
    InsufficientRAM,
}

impl PreparationError {
    pub fn error_description(&self) -> &'static str {
        match self {
            Self::InvalidDeviceTree => "invalid ios device tree",
            Self::InsufficientRAM => {
                "kernel, boot data and RAM disk do not fit below the ios framebuffer; select more RAM"
            }
        }
    }
}

impl fmt::Display for PreparationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.error_description())
    }
}

impl std::error::Error for PreparationError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootstrapError {
    Preparation(PreparationError),
    Configuration(ConfigurationError),
    MachO(MachOLoaderError),
    Memory(MemoryAccessError),
}

impl From<PreparationError> for BootstrapError {
    fn from(error: PreparationError) -> Self {
        Self::Preparation(error)
    }
}

impl From<ConfigurationError> for BootstrapError {
    fn from(error: ConfigurationError) -> Self {
        Self::Configuration(error)
    }
}

impl From<MachOLoaderError> for BootstrapError {
    fn from(error: MachOLoaderError) -> Self {
        Self::MachO(error)
    }
}

impl From<MemoryAccessError> for BootstrapError {
    fn from(error: MemoryAccessError) -> Self {
        Self::Memory(error)
    }
}

impl fmt::Display for BootstrapError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Preparation(error) => write!(formatter, "{error}"),
            Self::Configuration(error) => write!(formatter, "{error}"),
            Self::MachO(error) => write!(formatter, "{error}"),
            Self::Memory(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for BootstrapError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// All 16 registers the CPU starts with: the physical entry point in pc,
    /// and r0 pointing at `boot_args` (physical, the MMU is off).
    pub initial_registers: [u32; 16],
    pub boot_args_address: u32,
    pub device_tree_address: Option<u32>,
    pub device_tree_length: usize,
    pub memory_size_given_to_kernel: u32,
    /// The panic-log region (`/pram`), physical.
    pub pram_address: u32,
    pub pram_size: u32,
    /// Where the caller must put the root filesystem image, if one was asked
    /// for (physical, page-aligned; see `ram_disk_size`).
    pub ram_disk_address: Option<u32>,
}

impl Prepared {
    pub fn entry_point(&self) -> u32 {
        self.initial_registers[15]
    }
}

pub struct KernelBootstrap;

impl KernelBootstrap {
    const PRAM_SIZE: u32 = 0x1000;
    /// 1 MB: a section boundary for the iOS, and a multiple of any host page
    /// size, so the image can be mapped straight from its file.
    const RAM_DISK_ALIGNMENT: u32 = 0x10_0000;

    /// The boot-args used with a root RAM disk: root on `md0`, and AMFI's
    /// code-signing/entitlement enforcement off (the trimmed root filesystem
    /// isn't the signed original any more, so its binaries' signatures and
    /// entitlement hashes no longer match what's recorded for them;
    /// `amfi_get_out_of_my_way`/`cs_enforcement_disable` alone still left
    /// AMFI killing every exec with "missing or invalid entitlement hash",
    /// which put several daemons into a launchd respawn loop;
    /// `amfi_allow_any_signature` covers that check too). `fips_mode=0` skips
    /// corecrypto's FIPS power-on self-test in user space
    /// (`/usr/libexec/cc_fips_test`: "Bypassing FIPS mode for user space!"),
    /// whose RSA key generation alone was about 1.5 billion iOS instructions
    /// of every boot.
    pub const RAM_DISK_BOOT_ARGUMENTS: &'static str =
        "rd=md0 amfi_get_out_of_my_way=1 amfi_allow_any_signature=1 cs_enforcement_disable=1 fips_mode=0 -v";

    pub const CLCD_SECONDARY_WINDOW: u32 = 0x8920_0000;
    pub const DISPLAY_PIPE: u32 = 0x8900_0000;
    pub const S5L8922_XCLCD_BASE: u32 = 0x0540_0000;
    pub const S5L8922_XCLCD_WINDOW: u32 = Self::S5L8922_XCLCD_BASE | 0x8000_0000;

    /// - `peripheral_backing`: wraps each plain-storage peripheral region
    ///   before it's added (a tracing wrapper, for instance).
    /// - `ram_disk_size`: reserves room for a root filesystem image of this
    ///   many bytes, as iBoot does for a restore ramdisk: inside the static
    ///   region below `topOfKernelData`, so the kernel never hands its pages
    ///   out, and recorded in `/chosen/memory-map`. The caller loads the
    ///   image at `Prepared.ram_disk_address`.
    pub fn prepare<F, B>(
        mach_o: &[u8],
        device_tree: Option<&[u8]>,
        bus: &mut B,
        ram_disk_size: Option<i64>,
        boot_arguments: Option<&str>,
        boot_logo: Option<&BootLogoImage>,
        ram_bytes: usize,
        device: &BrightonDevice,
        mut peripheral_backing: F,
    ) -> Result<Prepared, BootstrapError>
    where
        F: FnMut(FlatPhysicalMemory) -> Box<dyn MemoryBus>,
        B: BootstrapMemory + ?Sized,
    {
        IOSMemoryLayout::validate_ram_size(ram_bytes as i64, device.kernel_virtual_base())?;
        if let Some(ram_disk_size) = ram_disk_size {
            if ram_disk_size <= 0 || ram_disk_size > ram_bytes as i64 {
                return Err(PreparationError::InsufficientRAM.into());
            }
        }
        let ram_disk_bytes = ram_disk_size.map(|size| size as u32);
        let framebuffer_address =
            IOSMemoryLayout::framebuffer_address(ram_bytes, device);
        if let Some(tree) = device_tree {
            if dt_map::nodes(tree).is_empty() {
                return Err(PreparationError::InvalidDeviceTree.into());
            }
        }
        let mut device_tree = device_tree.map(|tree| tree.to_vec());
        if let Some(tree) = device_tree.as_mut() {
            // Before any layout below: the clock patch grows the tree.
            dt_patch::patch_clock_placeholders(tree);
            dt_patch::patch_nvram_proxy_data(tree, dt_patch::DEFAULT_NVRAM_VARIABLES);
            dt_patch::patch_clock_frequencies(tree);
            if device.soc == SoC::S5L8922 {
                dt_patch::prepare_s5l8922_devices(tree);
            }
            if device.identifier == BrightonDevice::IPAD1.identifier {
                dt_patch::populate_ipad_identity(tree);
            }
            dt_patch::set_lcd_panel_id(tree, dt_patch::STAND_IN_LCD_PANEL_ID);
            dt_patch::set_dot_pitch(tree, device.dots_per_inch);
            dt_patch::set_display_scale(tree, device.display_scale);
            dt_patch::set_vram(tree, framebuffer_address, device.framebuffer_size());
            dt_patch::prepare_network_uart(tree, device.network_uart);
            if !device.starts_iop {
                dt_patch::hide_iop(tree);
            }
            let ram_range = IOSMemoryLayout::RAM_PHYSICAL_BASE
                ..IOSMemoryLayout::RAM_PHYSICAL_BASE
                    .wrapping_add(ram_bytes as u32);
            for region in dt_map::peripheral_regions(
                tree,
                ram_range,
                &[IOSMemoryLayout::low_sram_range()],
            ) {
                bus.add_region(peripheral_backing(FlatPhysicalMemory::new(
                    region.size as usize,
                    region.address,
                )));
            }
        }

        if device_tree.is_some() {
            Self::leave_display_controller_running(bus, framebuffer_address, device)?;
        }
        if let Some(logo) = boot_logo {
            let pixels =
                boot_logo::screen(logo, device.panel_width, device.panel_height);
            let mut bytes = Vec::with_capacity(pixels.len() * 4);
            for pixel in pixels {
                bytes.extend_from_slice(&pixel.to_le_bytes());
            }
            bus.write_bytes(&bytes, framebuffer_address)?;
        }

        let mut mach_o = mach_o.to_vec();
        KernelcachePatcher::skip_backlight_search(&mut mach_o);
        let image = MachOLoader::load(&mach_o, bus, |address| {
            device.physical_from_kernel_virtual(address)
        })?;

        // Each component on its own page after the kernel, as iBoot does;
        // `topOfKernelData` covers them all so the kernel's early allocator
        // never reuses this range. It goes straight into TTBR0 in the
        // kernel's start code, whose low 14 bits are ignored, hence the 16 KB
        // alignment.
        let boot_args_address = align(image.highest_address_used, 0x1000);
        let device_tree_address = align(
            boot_args_address.wrapping_add(BootArgsBuilder::STRUCT_SIZE as u32),
            0x1000,
        );
        // The RAM disk entry grows the tree, so it's added before the tree's
        // length is final; its address only depends on where the tree starts,
        // with slack for the entry itself.
        let initial_tree_length = device_tree
            .as_ref()
            .map(|tree| tree.len())
            .unwrap_or(0) as u32;
        let ram_disk_address = ram_disk_bytes.map(|_| {
            align(
                device_tree_address
                    .wrapping_add(initial_tree_length)
                    .wrapping_add(0x1000)
                    .wrapping_add(Self::PRAM_SIZE),
                Self::RAM_DISK_ALIGNMENT,
            )
        });
        if let (Some(ram_disk_address), Some(ram_disk_size), Some(tree)) = (
            ram_disk_address,
            ram_disk_bytes,
            device_tree.as_mut(),
        ) {
            dt_patch::add_ram_disk(tree, ram_disk_address, ram_disk_size);
            dt_patch::disable_secure_root_check(tree);
            dt_patch::enable_debugging(tree);
            dt_patch::mark_no_effaceable_storage(tree);
        }
        let device_tree_length = device_tree
            .as_ref()
            .map(|tree| tree.len())
            .unwrap_or(0) as u32;
        let pram_address =
            align(device_tree_address.wrapping_add(device_tree_length), 0x1000);
        if let Some(tree) = device_tree.as_mut() {
            dt_patch::patch_pram_region(tree, pram_address, Self::PRAM_SIZE);
        }
        let mut static_end = pram_address.wrapping_add(Self::PRAM_SIZE);
        if let (Some(ram_disk_address), Some(ram_disk_size)) =
            (ram_disk_address, ram_disk_bytes)
        {
            if ram_disk_address < static_end {
                return Err(PreparationError::InsufficientRAM.into());
            }
            static_end = ram_disk_address.wrapping_add(ram_disk_size);
        }
        let top_of_kernel_data = align(static_end, 0x4000);

        // The framebuffer sits at the top of DRAM; like iBoot's display
        // carve-out, it's left out of the memory given to the kernel so the
        // VM system never hands those pages out as ordinary RAM.
        let memory_size = framebuffer_address
            .wrapping_sub(IOSMemoryLayout::RAM_PHYSICAL_BASE)
            & !0xF_FFFF;
        if top_of_kernel_data
            >= IOSMemoryLayout::RAM_PHYSICAL_BASE
                .wrapping_add(memory_size)
        {
            return Err(PreparationError::InsufficientRAM.into());
        }

        // deviceTreeP is a kernel virtual address; everything else here is
        // physical. v_display 1 is iBoot's convention for the main LCD.
        let video = BootVideoInfo {
            base_address: framebuffer_address,
            display: 1,
            row_bytes: device.framebuffer_row_bytes(),
            width: device.panel_width as u32,
            height: device.panel_height as u32,
            depth: 32,
        };
        let boot_args = BootArgsBuilder::build(
            device.kernel_virtual_base(),
            IOSMemoryLayout::RAM_PHYSICAL_BASE,
            memory_size,
            top_of_kernel_data,
            if device_tree.is_some() {
                device.kernel_virtual_from_physical(device_tree_address)
            } else {
                0
            },
            device_tree_length,
            Some(video),
            boot_arguments.unwrap_or(if ram_disk_bytes.is_some() {
                Self::RAM_DISK_BOOT_ARGUMENTS
            } else {
                ""
            }),
            device.boot_args_version(),
        );
        bus.write_bytes(&boot_args, boot_args_address)?;
        if let Some(tree) = device_tree.as_ref() {
            bus.write_bytes(tree, device_tree_address)?;
        }

        let mut registers = image.initial_registers;
        registers[0] = boot_args_address;
        Ok(Prepared {
            initial_registers: registers,
            boot_args_address,
            device_tree_address: device_tree.is_some().then_some(device_tree_address),
            device_tree_length: device_tree_length as usize,
            memory_size_given_to_kernel: memory_size,
            pram_address,
            pram_size: Self::PRAM_SIZE,
            ram_disk_address,
        })
    }

    /// Convenience wrapper matching the Swift defaults: no RAM disk, no custom
    /// boot arguments, no boot logo, 1 GiB RAM, the iPod touch 4, identity
    /// peripheral backing.
    pub fn prepare_default(
        mach_o: &[u8],
        device_tree: Option<&[u8]>,
        bus: &mut SegmentedMemoryBus,
    ) -> Result<Prepared, BootstrapError> {
        Self::prepare(
            mach_o,
            device_tree,
            bus,
            None,
            None,
            None,
            IOSMemoryLayout::RAM_SIZE,
            &BrightonDevice::ipod_touch_4(),
            |memory| Box::new(memory),
        )
    }

    /// iBoot brings the LCD up to show the boot logo and leaves the CLCD
    /// controller running, and `AppleCLCD` refuses to load otherwise ("CLCD
    /// not initied by iBoot, driver will not load"): in its second register
    /// window (`clcd` `reg` index 1, physical `0x89200000`) it wants the
    /// enable bit, `+0x50` bit 0, and a nonzero panel size at `+0x60`, width
    /// in bits [10:0], height in bits [26:16]. This leaves exactly that state
    /// behind, for the panel's real 640x960.
    ///
    /// It also leaves the display pipe showing the boot logo in layer 1,
    /// which is where AppleDisplayPipe learns the panel's size: for whichever
    /// layer `+0x1038` says is on (bit 8 layer 0, bit 9 layer 1), width and
    /// height are the layer's window end (`+0x5060`, x in bits [26:16], y in
    /// [10:0]) minus its start (`+0x5050`). Without it, every framebuffer
    /// reported a 0x0 display, and CoreAnimation, clipping every frame to
    /// that, never drew anything.
    fn leave_display_controller_running<B: MemoryBus + ?Sized>(
        bus: &mut B,
        framebuffer_address: u32,
        device: &BrightonDevice,
    ) -> Result<(), MemoryAccessError> {
        let width = device.panel_width as u32;
        let height = device.panel_height as u32;
        if device.soc == SoC::S5L8922 {
            let base = Self::S5L8922_XCLCD_WINDOW;
            bus.write_word32(0x20085, base)?;
            // 7C145 selects its default IOSurface from the globally enabled
            // window.
            bus.write_word32(1 << 4, base + 4)?;
            bus.write_word32(1, base + 0x1B10)?;
            bus.write_word32(0x200700, base + 0x20)?;
            bus.write_word32(framebuffer_address, base + 0x24)?;
            bus.write_word32(width, base + 0x28)?;
            bus.write_word32((width << 16) | height, base + 0x30)?;
            return Ok(());
        }
        bus.write_word32(
            (height << 16) | width,
            Self::CLCD_SECONDARY_WINDOW + 0x60,
        )?;
        bus.write_word32(1, Self::CLCD_SECONDARY_WINDOW + 0x50)?;
        // Layer 1, as openiBoot's A4 clcd.c programs a window: enabled,
        // 32-bit pixels, the boot framebuffer, its stride, and the window.
        bus.write_word32(1, Self::DISPLAY_PIPE + 0x5040)?;
        bus.write_word32(framebuffer_address, Self::DISPLAY_PIPE + 0x5044)?;
        bus.write_word32(
            (device.framebuffer_row_bytes() & !0x3F) | 2,
            Self::DISPLAY_PIPE + 0x5048,
        )?;
        bus.write_word32(0, Self::DISPLAY_PIPE + 0x5050)?;
        bus.write_word32((width << 16) | height, Self::DISPLAY_PIPE + 0x5060)?;
        bus.write_word32(1 << 9, Self::DISPLAY_PIPE + 0x1038)?;
        Ok(())
    }

    fn align(value: u32, alignment: u32) -> u32 {
        (value.wrapping_add(alignment - 1)) & !(alignment - 1)
    }
}

fn align(value: u32, alignment: u32) -> u32 {
    KernelBootstrap::align(value, alignment)
}
