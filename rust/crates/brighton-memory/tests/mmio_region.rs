use brighton_memory::{MemoryAccessError, MemoryBus, MMIODevice, MMIORegion};

struct Registers {
    regs: [u32; 4],
}

impl MMIODevice for Registers {
    fn read_register(&mut self, offset: u32) -> u32 {
        self.regs[(offset / 4) as usize]
    }
    fn write_register(&mut self, value: u32, offset: u32) {
        self.regs[(offset / 4) as usize] = value;
    }
}

fn region() -> MMIORegion<Registers> {
    MMIORegion::new(Registers { regs: [0; 4] }, 0x1000, 16)
}

#[test]
fn reads_narrow_fields_from_containing_register() {
    let mut mmio = region();
    mmio.device_mut().regs[1] = 0x1122_3344;
    assert_eq!(mmio.read_word32(0x1004).unwrap(), 0x1122_3344);
    assert_eq!(mmio.read_word16(0x1004).unwrap(), 0x3344);
    assert_eq!(mmio.read_word16(0x1006).unwrap(), 0x1122);
    assert_eq!(mmio.read_byte(0x1005).unwrap(), 0x33);
    assert_eq!(mmio.read_byte(0x1007).unwrap(), 0x11);
}

#[test]
fn writes_narrow_fields_merge_into_register() {
    let mut mmio = region();
    mmio.write_word32(0xAABB_CCDD, 0x1000).unwrap();
    assert_eq!(mmio.device().regs[0], 0xAABB_CCDD);
    mmio.write_byte(0x11, 0x1001).unwrap();
    assert_eq!(mmio.device().regs[0], 0xAABB_11DD);
    mmio.write_word16(0x2233, 0x1002).unwrap();
    assert_eq!(mmio.device().regs[0], 0x2233_11DD);
}

#[test]
fn unaligned_word32_write_merges() {
    let mut mmio = region();
    mmio.device_mut().regs[0] = 0x1122_3344;
    mmio.write_word32(0xDEAD_BEEF, 0x1001).unwrap();
    // Swift's merge shifts the full 32-bit value by 8 with a full mask, so only
    // the shifted bytes land: low byte of value (EF) goes to byte 1 and so on.
    assert_eq!(mmio.device().regs[0], 0xADBE_EF44);
}

#[test]
fn out_of_window_is_unmapped() {
    let mut mmio = region();
    assert_eq!(
        mmio.read_byte(0x0FFF).unwrap_err(),
        MemoryAccessError::UnmappedAddress(0x0FFF)
    );
    assert_eq!(
        mmio.read_byte(0x1010).unwrap_err(),
        MemoryAccessError::UnmappedAddress(0x1010)
    );
    assert_eq!(mmio.window(), Some((0x1000, 16)));
}
