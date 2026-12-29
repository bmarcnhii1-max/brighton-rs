use brighton_memory::{FlatPhysicalMemory, MemoryBus};
use brighton_platform::{
    ArmV7CpuPower, BrightonDevice, S5L8922XCPUPower, RAM_PHYSICAL_BASE,
};

fn kernel() -> Vec<u8> {
    let names = b"\0_ml_arm_sleep\0_ExceptionLowVectorsBase\0";
    let mut data = vec![0u8; 76];
    let write = |data: &mut Vec<u8>, offset: usize, value: u32| {
        data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    };
    for (offset, value) in [
        (0usize, 0xFEED_FACEu32),
        (16, 1),
        (20, 24),
        (28, 2),
        (32, 24),
        (36, 52),
        (40, 2),
        (44, 76),
        (48, names.len() as u32),
        (52, 1),
        (60, 0xC000_0100),
        (64, 15),
        (72, 0xC000_0200),
    ] {
        write(&mut data, offset, value);
    }
    data.extend_from_slice(names);
    data
}

fn memory() -> FlatPhysicalMemory {
    let mut ram = FlatPhysicalMemory::new(0x1000, RAM_PHYSICAL_BASE);
    ram.write_word32(0xEE07_3F9A, 0x4000_0120).unwrap();
    ram.write_word32(0xEAFF_FFFE, 0x4000_0124).unwrap();
    ram.write_word32(0xE28F_F040, 0x4000_0200).unwrap();
    ram
}

struct MockCpu {
    pc: u32,
    cpsr_raw: u32,
    cp15_sctlr: u32,
    virtual_time: u64,
    resets: u32,
}

impl MockCpu {
    fn new() -> Self {
        Self {
            pc: 0,
            cpsr_raw: 0,
            cp15_sctlr: 0,
            virtual_time: 0,
            resets: 0,
        }
    }
}

impl ArmV7CpuPower for MockCpu {
    fn reset(&mut self) {
        self.resets += 1;
    }

    fn reset_cp15(&mut self) {
        self.cp15_sctlr = 0;
    }

    fn set_cpsr_raw(&mut self, raw: u32) {
        self.cpsr_raw = raw;
    }

    fn set_pc(&mut self, pc: u32) {
        self.pc = pc;
    }
}

#[test]
fn wake_resets_cpu_translation_and_runs_guest_reset_vector() {
    let mut ram = memory();
    let mut power = S5L8922XCPUPower::new(&kernel(), BrightonDevice::IPodTouch3, &mut ram).unwrap();
    assert_eq!(power.sleep_loop(), 0xC000_0124);
    assert!(!power.sleeping());

    let mut cpu = MockCpu::new();
    cpu.pc = power.sleep_loop();
    power.wake(&mut cpu);
    assert_eq!(cpu.pc, power.sleep_loop());

    cpu.cp15_sctlr = 1;
    cpu.virtual_time = 12345;
    let time = cpu.virtual_time;
    power.enter_sleep();
    assert!(power.sleeping());
    power.wake(&mut cpu);
    assert!(!power.sleeping());
    assert_eq!(cpu.pc, 0x4000_0000);
    assert_eq!(cpu.cpsr_raw, 0xD3);
    assert_eq!(cpu.cp15_sctlr, 0);
    assert_eq!(cpu.virtual_time, time);
    assert_eq!(ram.read_word32(0x4000_0200).unwrap(), 0xE28F_F040);
    assert_eq!(cpu.resets, 1);
}

#[test]
fn rejects_missing_symbols_wrong_instructions_and_other_devices() {
    let mut ram = memory();
    assert!(S5L8922XCPUPower::new(&[], BrightonDevice::IPodTouch3, &mut ram).is_none());
    for device in [BrightonDevice::IPodTouch4, BrightonDevice::IPad1] {
        assert!(S5L8922XCPUPower::new(&kernel(), device, &mut ram).is_none());
    }
    for address in [0x4000_0120u32, 0x4000_0124, 0x4000_0200] {
        let original = ram.read_word32(address).unwrap();
        ram.write_word32(0, address).unwrap();
        assert!(S5L8922XCPUPower::new(&kernel(), BrightonDevice::IPodTouch3, &mut ram).is_none());
        ram.write_word32(original, address).unwrap();
    }
}
