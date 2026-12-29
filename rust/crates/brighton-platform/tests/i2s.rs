use std::cell::{Cell, RefCell};
use std::rc::Rc;

use brighton_memory::{FlatPhysicalMemory, MemoryBus};
use brighton_platform::{
    DMAEndpoint, SharedMemory, S5L8930XCDMA, S5L8930XI2S,
};

fn collector() -> (Rc<RefCell<Vec<f32>>>, impl FnMut(&[f32], u32) + 'static) {
    let samples = Rc::new(RefCell::new(Vec::new()));
    let observed = samples.clone();
    (samples, move |pcm: &[f32], _rate: u32| {
        observed.borrow_mut().extend_from_slice(pcm);
    })
}

#[test]
fn fifo_paces_stereo_and_stops_idle_without_losing_prefill() {
    let controller = S5L8930XI2S::new(false);
    let tick = Rc::new(Cell::new(0u64));
    let tick_source = tick.clone();
    controller.set_current_tick(move || tick_source.get());
    let (samples, output) = collector();
    controller.set_output(output);
    controller.set_sample_rate(48000);
    for byte in [0u8, 0x80, 0xFF, 0x7F, 0, 0x40, 0, 0xC0] {
        controller.dma_push(byte);
    }
    assert_eq!(controller.dma_space(), 1016);
    controller.write_register(4, 8);
    assert_eq!(controller.read_register(0) & 2, 0);
    tick.set(499);
    controller.advance(499);
    assert!(samples.borrow().is_empty());
    tick.set(1000);
    controller.advance(1000);
    assert_eq!(
        *samples.borrow(),
        vec![-1.0, 32767.0 / 32768.0, 0.5, -0.5]
    );
    assert_eq!(controller.dma_space(), 1024);
    controller.write_register(0, 8);
    assert_eq!(controller.read_register(0) & 2, 2);
    assert_eq!(controller.event_deadline_tick(), None);
}

#[test]
fn serial_clock_width_does_not_change_sixteen_bit_stereo_samples() {
    for clocks in [0u32, 8, 16, 24] {
        let controller = S5L8930XI2S::new(false);
        let (samples, output) = collector();
        controller.set_output(output);
        controller.set_sample_rate(44100);
        controller.write_register(0x0310_0081 | clocks, 4);
        controller.write_register(6, 8);
        for byte in [0u8, 0x80, 0xFF, 0x7F, 0, 0x40, 0, 0xC0] {
            controller.dma_push(byte);
        }
        controller.advance(1089);
        assert_eq!(
            *samples.borrow(),
            vec![-1.0, 32767.0 / 32768.0, 0.5, -0.5],
            "TXCON clock bits {clocks}"
        );
        assert_eq!(controller.dma_space(), 1024);
    }
}

#[test]
fn mono_fifo_duplicates_samples_without_doubling_their_rate() {
    let controller = S5L8930XI2S::new(true);
    let (samples, output) = collector();
    controller.set_output(output);
    controller.set_sample_rate(48000);
    controller.write_register(4, 8);
    for byte in [0u8, 0x40, 0, 0xC0] {
        controller.dma_push(byte);
    }
    controller.advance(500);
    assert_eq!(*samples.borrow(), vec![0.5, 0.5]);
    assert_eq!(controller.dma_space(), 1022);
    controller.advance(1000);
    assert_eq!(*samples.borrow(), vec![0.5, 0.5, -0.5, -0.5]);
    assert_eq!(controller.dma_space(), 1024);
    controller.write_register(0, 8);
    controller.advance(2000);
    assert_eq!(samples.borrow().len(), 4);
}

#[test]
fn wide_pcm_samples_are_signed_thirty_two_bit() {
    let controller = S5L8930XI2S::new(false);
    let (samples, output) = collector();
    controller.set_output(output);
    controller.set_sample_rate(8000);
    controller.write_register(0x40, 4);
    controller.write_register(4, 8);
    controller.write_register(0x8000_0000, 0x10);
    controller.write_register(0x4000_0000, 0x10);
    controller.advance(3000);
    assert_eq!(*samples.borrow(), vec![-1.0, 0.5]);
}

#[test]
fn unsupported_sample_rate_is_reported_and_ignored() {
    let controller = S5L8930XI2S::new(false);
    let messages = Rc::new(RefCell::new(Vec::new()));
    let observed = messages.clone();
    controller.set_report(move |line| observed.borrow_mut().push(line.to_string()));
    controller.set_sample_rate(1000);
    assert_eq!(controller.sample_rate(), 0);
    assert_eq!(*messages.borrow(), vec!["i2s unsupported sample rate 1000"]);
}

#[test]
fn paused_dma_keeps_current_command_address_and_residual() {
    let ram = Rc::new(RefCell::new(FlatPhysicalMemory::new(0x10000, 0)));
    let shared: SharedMemory = ram.clone();
    let controller = Rc::new(S5L8930XI2S::new(false));
    let dma = Rc::new(RefCell::new(S5L8930XCDMA::new(shared, |_, _| {})));
    {
        let dma_engine = dma.clone();
        controller.set_dma_request(move || {
            if let Ok(mut engine) = dma_engine.try_borrow_mut() {
                engine.pump_peripherals();
            }
        });
    }
    dma.borrow_mut().attach(&controller, 0x8450_0410);
    controller.set_sample_rate(48000);
    controller.write_register(4, 8);
    for (descriptor, next, buffer, command) in [
        (0x1000u32, 0x1020u32, 0x2000u32, 3u32),
        (0x1020, 0x1040, 0x5000, 0x103),
    ] {
        let mut memory = ram.borrow_mut();
        memory.write_word32(next, descriptor).unwrap();
        memory.write_word32(command, descriptor + 4).unwrap();
        memory.write_word32(buffer, descriptor + 8).unwrap();
        memory.write_word32(4096, descriptor + 12).unwrap();
    }
    {
        let mut engine = dma.borrow_mut();
        engine.write_register(2, 0x1A004);
        engine.write_register(0x8450_0410, 0x1A008);
        engine.write_register(0x1000, 0x1A014);
        engine.write_register(9, 0x1A000);
        assert_eq!(engine.read_register(0x1A010), 0x2400);
        assert_eq!(engine.read_register(0x1A00C), 3072);
    }
    controller.advance(400000);
    {
        let mut engine = dma.borrow_mut();
        assert_eq!(engine.read_register(0x1A014), 0x1020);
        let address = engine.read_register(0x1A010);
        let residual = engine.read_register(0x1A00C);
        assert_eq!(address, 0x5080);
        let csr = engine.read_register(0x1A000);
        engine.write_register(csr | 4, 0x1A000);
        assert_eq!(engine.read_register(0x1A010), address);
        assert_eq!(engine.read_register(0x1A00C), residual);
        engine.write_register(2, 0x1A000);
        assert_eq!(engine.read_register(0x1A010), address);
        assert_eq!(engine.read_register(0x1A014), 0x1020);
    }
}
