mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_input::InputEvent;
use brighton_memory::{FlatPhysicalMemory, MemoryBus, SegmentedMemoryBus};
use brighton_platform::{
    BrightonDevice, I2CDevice, SPISlave, S5L8922XScaler, S5L8930XDisplayPipe, S5L8930XPlatform,
    S5L8930XUART, SharedMemoryBus, TCA6408GPIO,
};

#[test]
fn ios3_uart_zero_uses_interrupt_24() {
    let (_cpu, _ram, _shared, platform) =
        common::platform_for(BrightonDevice::IPodTouch3, 16, None);
    platform.network_uart.borrow_mut().write_register(
        S5L8930XUART::TRANSMIT_INTERRUPT_ENABLE,
        S5L8930XUART::CONTROL,
    );
    assert_eq!(
        platform
            .interrupt_controller
            .borrow_mut()
            .read_register(8),
        1 << 24
    );
    platform
        .network_uart
        .borrow_mut()
        .write_register(0, S5L8930XUART::CONTROL);
    assert_eq!(
        platform
            .interrupt_controller
            .borrow_mut()
            .read_register(8),
        0
    );
}

#[test]
fn ios3_cdma_channel_one_starts_at_interrupt_43() {
    let (_cpu, ram, _shared, platform) =
        common::platform_for(BrightonDevice::IPodTouch3, 0x1000, None);
    {
        let mut memory = ram.borrow_mut();
        for (chain, command, buffer) in [
            (0x100u32, 0x30103u32, 0x400u32),
            (0x200, 0x103, 0x500),
        ] {
            memory.write_word32(chain + 0x20, chain).unwrap();
            memory.write_word32(command, chain + 4).unwrap();
            memory.write_word32(buffer, chain + 8).unwrap();
            memory.write_word32(16, chain + 12).unwrap();
        }
    }
    let cdma = platform.cdma.clone();
    let mut engine = cdma.borrow_mut();
    engine
        .aes
        .write_register(1 << 8 | 1 << 16 | 1 << 17, 0x1000);
    engine.write_register(6, 0);
    for (channel, csr, chain) in [(1u32, 0x188u32, 0x100u32), (2, 0x88, 0x200)] {
        engine.write_register(2, channel << 12);
        engine.write_register(chain, channel << 12 | 0x14);
        engine.write_register(csr, channel << 12);
        engine.write_register(16, channel << 12 | 0xC);
    }
    for channel in [1u32, 2] {
        let csr = engine.read_register(channel << 12) | 1;
        engine.write_register(csr, channel << 12);
    }
    drop(engine);
    assert_eq!(
        platform
            .interrupt_controller
            .borrow_mut()
            .read_register(0x10008),
        3 << 11
    );
    let mut engine = cdma.borrow_mut();
    for channel in [1u32, 2] {
        let csr = engine.read_register(channel << 12);
        engine.write_register(csr, channel << 12);
    }
    drop(engine);
    assert_eq!(
        platform
            .interrupt_controller
            .borrow_mut()
            .read_register(0x10008),
        0
    );
}

#[test]
fn ios3_timer_uses_direct_fiq_and_its_own_control_register() {
    let (cpu, _ram, _shared, platform) =
        common::platform_for(BrightonDevice::IPodTouch3, 16, None);
    let mut bus = SegmentedMemoryBus::new(platform.regions());
    bus.write_word32(1, 0xBF10_0220).unwrap();
    bus.write_word32(2, 0x3F10_0208).unwrap();
    platform.device_event_due(32);
    assert!(cpu.fiq_asserted.get());
    assert!(!cpu.irq_asserted.get());
    platform
        .interrupt_controller
        .borrow_mut()
        .set_line(1, true);
    platform
        .interrupt_controller
        .borrow_mut()
        .set_line(1, false);
    assert!(cpu.fiq_asserted.get());
    bus.write_word32(3, 0xBF10_0220).unwrap();
    assert!(!cpu.fiq_asserted.get());
    assert_eq!(bus.read_word32(0x3F10_0220).unwrap() & 3, 1);
}

#[test]
fn ipad_expander_interrupt_follows_input_changes() {
    for device in BrightonDevice::ALL {
        let (_cpu, _ram, _shared, platform) = common::platform_for(device, 16, None);
        let Some(expander) = platform.gpio_expander.clone() else {
            assert_ne!(device, BrightonDevice::IPad1);
            continue;
        };
        let pin = TCA6408GPIO::INTERRUPT_PIN;
        assert!(platform.gpio.level_of_pin(pin));
        expander.borrow_mut().set_inputs(0xFE);
        assert!(!platform.gpio.level_of_pin(pin));
        assert_eq!(expander.borrow_mut().read(0, 1), Some(vec![0xFE]));
        assert!(platform.gpio.level_of_pin(pin));
    }
}

#[test]
fn display_rates_keep_touch_deadlines_and_audio_clock() {
    for rate in [15i32, 30, 60] {
        let (cpu, _ram, _shared, platform) =
            common::platform_for(BrightonDevice::IPodTouch4, 16, None);
        platform.set_frame_rate(rate);
        platform.i2s0.set_sample_rate(48000);
        let received = Rc::new(RefCell::new(Vec::<f32>::new()));
        let observed = received.clone();
        platform.i2s0.set_output(move |samples, hz| {
            assert_eq!(hz, 48000);
            observed.borrow_mut().extend_from_slice(samples);
        });
        platform.i2s0.write_register(4, 8);
        platform.i2s0.write_register(0x8000, 0x10);
        platform.i2s0.write_register(0x7FFF, 0x10);
        platform
            .device_event_due(500 * S5L8930XPlatform::INSTRUCTIONS_PER_TIMEBASE_TICK);
        assert_eq!(*received.borrow(), vec![-1.0, 32767.0 / 32768.0]);
        platform.i2s0.write_register(0, 8);
        assert_eq!(
            cpu.next_device_event_at.get(),
            400_000 * S5L8930XPlatform::INSTRUCTIONS_PER_TIMEBASE_TICK
        );
        let frame_tick = 24_000_000u64 / rate as u64;
        let mut tick = 400_000u64;
        while tick <= frame_tick * 2 {
            platform.device_event_due(
                tick * S5L8930XPlatform::INSTRUCTIONS_PER_TIMEBASE_TICK,
            );
            let status = platform
                .display_pipe
                .borrow_mut()
                .read_register(S5L8930XDisplayPipe::INTERRUPT_STATUS);
            assert_eq!(
                status & S5L8930XDisplayPipe::VBLANK,
                if tick % frame_tick == 0 { 1 } else { 0 }
            );
            platform
                .display_pipe
                .borrow_mut()
                .write_register(u32::MAX, S5L8930XDisplayPipe::INTERRUPT_STATUS);
            assert_eq!(
                cpu.next_device_event_at.get(),
                (tick + 400_000) * S5L8930XPlatform::INSTRUCTIONS_PER_TIMEBASE_TICK
            );
            tick += 400_000;
        }
    }
}

#[test]
fn event_deadlines_follow_the_timebase() {
    let instructions = S5L8930XPlatform::INSTRUCTIONS_PER_TIMEBASE_TICK;
    let (cpu, _ram, _shared, platform) =
        common::platform_for(BrightonDevice::IPodTouch4, 16, None);
    platform.i2s0.write_register(0, 8);
    platform.device_event_due(500 * instructions);
    assert_eq!(cpu.next_device_event_at.get(), 400_000 * instructions);
    platform.device_event_due(400_000 * instructions);
    assert_eq!(cpu.next_device_event_at.get(), 800_000 * instructions);
    assert_eq!(instructions, 16);
}

#[test]
fn devices_answer_at_both_aliases() {
    let (_cpu, _ram, _shared, platform) =
        common::platform_for(BrightonDevice::IPodTouch4, 16, None);
    let mut bus = SegmentedMemoryBus::new(platform.regions());
    bus.write_word32(1, 0xBF60_0014).unwrap();
    assert_eq!(bus.read_word32(0x3F60_0014).unwrap() & 1, 0);
    bus.write_word32(1 << 4, 0x8630_0100).unwrap();
    assert_eq!(
        bus.read_word32(0x0630_0100).unwrap() & (1 << 1),
        1 << 1
    );
}

#[test]
fn platform_routes_home_through_both_gpio_aliases() {
    let (_cpu, _ram, _shared, platform) =
        common::platform_for(BrightonDevice::IPodTouch3, 0x1000, None);
    let mut bus = SegmentedMemoryBus::new(platform.regions());
    bus.write_word32(0x20C, 0x8300_02D8).unwrap();
    platform.handle(InputEvent::HomeButton { pressed: true });
    assert_eq!(bus.read_word32(0x0300_0814).unwrap(), 1 << 22);
    assert_eq!(bus.read_word32(0x8300_02D8).unwrap() & 1, 0);
    bus.write_word32(1 << 22, 0x8300_0814).unwrap();
    assert_eq!(bus.read_word32(0x0300_0814).unwrap(), 0);
    bus.write_word32(0x210, 0x8300_05BC).unwrap();
    assert_eq!(bus.read_word32(0x0300_05BC).unwrap(), 0x210);
}

#[test]
fn only_ipod3_maps_both_h2p_controllers_and_their_aliases() {
    for device in BrightonDevice::ALL {
        let (_cpu, _ram, _shared, platform) = common::platform_for(device, 0x1000, None);
        assert_eq!(platform.h2p_dart.is_some(), device == BrightonDevice::IPodTouch3);
        assert_eq!(platform.h2p_dart1.is_some(), device == BrightonDevice::IPodTouch3);
        if device != BrightonDevice::IPodTouch3 {
            continue;
        }
        let mut bus = SegmentedMemoryBus::new(platform.regions());
        bus.write_word32(0x0000_1001, 0x3FE0_0008).unwrap();
        assert_eq!(bus.read_word32(0xBFE0_0008).unwrap(), 0x0000_1001);
        bus.write_word32(0x0000_2001, 0xBFF0_0008).unwrap();
        assert_eq!(bus.read_word32(0x3FF0_0008).unwrap(), 0x0000_2001);
        assert_eq!(bus.read_word32(0x3FE0_0008).unwrap(), 0x0000_1001);
    }
}

#[test]
fn ios3_scaler_aliases_override_the_generic_peripheral_backing() {
    let (_cpu, _ram, _shared, platform) =
        common::platform_for(BrightonDevice::IPodTouch3, 16, None);
    let base = S5L8922XScaler::BASE;
    let alias = base | 0x8000_0000;
    let mut regions = platform.regions();
    regions.push(Box::new(FlatPhysicalMemory::new(0x1000, alias)));
    let mut bus = SegmentedMemoryBus::new(regions);
    bus.write_word32(0x200, base + 4).unwrap();
    assert_eq!(bus.read_word32(alias + 4).unwrap(), 0x200);
    bus.write_word32(0x202, alias + 4).unwrap();
    assert_eq!(bus.read_word32(base + 4).unwrap(), 0);
    for device in [BrightonDevice::IPad1, BrightonDevice::IPodTouch4] {
        let (_cpu, _ram, _shared, platform) = common::platform_for(device, 16, None);
        assert!(platform.m2_scaler.is_none());
    }
}

#[test]
fn dma_transfers_finish_after_audio_consumes_fifo() {
    for device in BrightonDevice::ALL {
        let (ram, shared) = common::shared_ram(0x10000, 0);
        let cpu = Rc::new(common::MockCpu::new(shared.clone()));
        let platform = S5L8930XPlatform::new(cpu, device, None);
        let channel: u32 = if device == BrightonDevice::IPodTouch3 {
            0x8701_5000
        } else {
            0x8701_A000
        };
        let fifo: u32 = if device == BrightonDevice::IPodTouch3 {
            0x8450_0000
        } else {
            0x8450_0410
        };
        let mut regions: Vec<Box<dyn MemoryBus>> = vec![Box::new(SharedMemoryBus(shared.clone()))];
        regions.extend(platform.regions());
        let mut bus = SegmentedMemoryBus::new(regions);
        {
            let mut memory = ram.borrow_mut();
            memory.write_bytes(&vec![0x40; 2048], 0x2000).unwrap();
            for (offset, value) in [
                (0u32, 0u32),
                (4, 0x103),
                (8, 0x2000),
                (12, 2048),
            ] {
                memory.write_word32(value, 0x1000 + offset).unwrap();
            }
        }
        platform.i2s0.set_sample_rate(48000);
        bus.write_word32(4, 0x8450_0408).unwrap();
        bus.write_word32(fifo, channel + 8).unwrap();
        bus.write_word32(2, channel + 4).unwrap();
        bus.write_word32(0x1000, channel + 0x14).unwrap();
        bus.write_word32(1 | 8, channel).unwrap();
        assert_eq!(bus.read_word32(channel).unwrap() & (1 << 19), 0);
        let received = Rc::new(RefCell::new(Vec::<f32>::new()));
        let observed = received.clone();
        platform.i2s0.set_output(move |samples, _| {
            observed.borrow_mut().extend_from_slice(samples);
        });
        platform
            .i2s0
            .advance(if device == BrightonDevice::IPodTouch3 {
                256_000
            } else {
                128_000
            });
        assert_eq!(
            bus.read_word32(channel).unwrap() & (1 << 19),
            1 << 19
        );
        platform
            .i2s0
            .advance(if device == BrightonDevice::IPodTouch3 {
                512_000
            } else {
                256_000
            });
        let expected = if device == BrightonDevice::IPodTouch3 {
            2048
        } else {
            1024
        };
        assert_eq!(received.borrow().len(), expected);
        assert!(received
            .borrow()
            .iter()
            .all(|sample| *sample == 0x4040 as f32 / 32768.0));
    }
}


#[test]
fn ipad_saves_nor_through_spi_chain() {
    let contents = vec![0xFFu8; 1 << 20];
    let (_cpu, _ram, _shared, platform) =
        common::platform_for(BrightonDevice::IPad1, 0x1000, Some(&contents));
    let flash = platform.nor_flash.clone().unwrap();
    let send = |bytes: &[u8]| {
        let mut driver = flash.borrow_mut();
        driver.chip_select_changed(true);
        for byte in bytes {
            let _ = driver.exchange(*byte);
        }
        driver.chip_select_changed(false);
    };
    send(&[0x50]);
    send(&[0x01, 0x00]);
    send(&[0x06]);
    send(&[0x02, 0x0F, 0xA0, 0x00, 0x42]);
    assert!(flash.borrow().dirty());
    assert_eq!(flash.borrow().storage()[0xFA000], 0x42);
}
