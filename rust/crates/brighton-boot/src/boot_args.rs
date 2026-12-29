//! The `boot_args` and `Boot_Video` layouts follow XNU
//! `pexpert/arm/boot.h`; Brighton supplies them because it does not run iBoot.
//! Ported from `engine/boot/BootArgsBuilder.swift`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootVideoInfo {
    pub base_address: u32,
    pub display: u32,
    pub row_bytes: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}

pub struct BootArgsBuilder;

impl BootArgsBuilder {
    /// `sizeof(boot_args)` on 32-bit ARM: 2+2+4+4+4+4 (header fields) +
    /// 24 (Boot_Video, six uint32_t) + 4 (machineType) + 4 (deviceTreeP) +
    /// 4 (deviceTreeLength) + 256 (CommandLine) + 4 (bootFlags) +
    /// 4 (memSizeActual) = 320.
    pub const STRUCT_SIZE: usize = 320;

    pub const REVISION: u16 = 1; // kBootArgsRevision
    /// The iPod4,1 6.1.6 kernel panics on a boot_args version other than 3.
    pub const VERSION: u16 = 3;
    pub const BOOT_LINE_LENGTH: usize = 256; // BOOT_LINE_LENGTH

    pub fn build(
        virt_base: u32,
        phys_base: u32,
        mem_size: u32,
        top_of_kernel_data: u32,
        device_tree_p: u32,
        device_tree_length: u32,
        video: Option<BootVideoInfo>,
        command_line: &str,
        version: u16,
    ) -> Vec<u8> {
        let mut data = vec![0u8; Self::STRUCT_SIZE];

        fn write_u16(data: &mut [u8], value: u16, offset: usize) {
            data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        fn write_u32(data: &mut [u8], value: u32, offset: usize) {
            data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }

        write_u16(&mut data, Self::REVISION, 0);
        write_u16(&mut data, version, 2);
        write_u32(&mut data, virt_base, 4);
        write_u32(&mut data, phys_base, 8);
        write_u32(&mut data, mem_size, 12);
        write_u32(&mut data, top_of_kernel_data, 16);
        // Boot_Video at offset 20 (24 bytes). Left zeroed when no video is
        // described, an honest "no display" rather than a guessed address the
        // kernel would fault trying to draw through.
        if let Some(video) = video {
            write_u32(&mut data, video.base_address, 20);
            write_u32(&mut data, video.display, 24);
            write_u32(&mut data, video.row_bytes, 28);
            write_u32(&mut data, video.width, 32);
            write_u32(&mut data, video.height, 36);
            write_u32(&mut data, video.depth, 40);
        }
        // machineType — not modeled; 0 is "unknown", not a wrong guess dressed
        // up as a real value.
        write_u32(&mut data, 0, 44);
        write_u32(&mut data, device_tree_p, 48);
        write_u32(&mut data, device_tree_length, 52);
        if !command_line.is_empty() {
            for (index, byte) in command_line
                .as_bytes()
                .iter()
                .take(Self::BOOT_LINE_LENGTH - 1)
                .enumerate()
            {
                data[56 + index] = *byte;
            }
        }
        write_u32(&mut data, 0, 312); // bootFlags
        write_u32(&mut data, mem_size, 316); // memSizeActual

        data
    }

    /// Convenience wrapper using the default boot_args version (3).
    pub fn build_default(
        virt_base: u32,
        phys_base: u32,
        mem_size: u32,
        top_of_kernel_data: u32,
        device_tree_p: u32,
        device_tree_length: u32,
        video: Option<BootVideoInfo>,
        command_line: &str,
    ) -> Vec<u8> {
        Self::build(
            virt_base,
            phys_base,
            mem_size,
            top_of_kernel_data,
            device_tree_p,
            device_tree_length,
            video,
            command_line,
            Self::VERSION,
        )
    }
}
