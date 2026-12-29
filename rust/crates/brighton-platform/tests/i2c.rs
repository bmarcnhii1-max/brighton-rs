use std::cell::{Cell, RefCell};
use std::rc::Rc;

use brighton_platform::{
    I2CDevice, S5L8930XI2C, CD3282Mikey, CS42L59Codec, CS42L61Codec, D1815PMU, TCA6408GPIO,
};

struct Harness {
    line: Rc<Cell<bool>>,
    i2c: S5L8930XI2C,
    pmu: Rc<RefCell<D1815PMU>>,
}

fn harness() -> Harness {
    let line = Rc::new(Cell::new(false));
    let observed = line.clone();
    let mut i2c = S5L8930XI2C::new(move |asserted| observed.set(asserted));
    let pmu = i2c.attach(D1815PMU::new(), D1815PMU::ADDRESS);
    Harness { line, i2c, pmu }
}

impl Harness {
    fn start(&mut self, address: u8, register: u8, count: usize, data: Option<&[u8]>) {
        self.i2c.write_register(u32::from(address), 0x00);
        self.i2c.write_register(u32::from(register), 0x10);
        self.i2c.write_register(count as u32, 0x18);
        for byte in data.unwrap_or(&[]) {
            self.i2c.write_register(u32::from(*byte), 0x20);
        }
        self.i2c
            .write_register(if data.is_none() { 4 } else { 5 }, 0x24);
    }

    fn acknowledge(&mut self) -> u32 {
        let status = self.i2c.read_register(0x0C);
        self.i2c.write_register(status, 0x0C);
        status
    }
}

#[test]
fn write_then_read_back_through_pmu_register_file() {
    let mut h = harness();
    h.start(0x74, 0x50, 3, Some(&[0x11, 0x22, 0x33]));
    assert!(h.line.get());
    assert_eq!(h.acknowledge(), S5L8930XI2C::STATUS_DONE);
    assert!(!h.line.get());
    assert_eq!(&h.pmu.borrow().registers[0x50..=0x52], &[0x11, 0x22, 0x33]);

    h.start(0x74, 0x51, 2, None);
    assert_eq!(h.acknowledge(), S5L8930XI2C::STATUS_DONE);
    assert_eq!(
        [h.i2c.read_register(0x20), h.i2c.read_register(0x20)],
        [0x22, 0x33]
    );
}

#[test]
fn transfer_to_absent_device_is_not_acknowledged() {
    let mut h = harness();
    h.start(0x4A, 0, 1, None);
    assert!(h.line.get());
    assert_eq!(h.acknowledge(), S5L8930XI2C::STATUS_NOT_ACKNOWLEDGED);
    assert!(!h.line.get());
}

#[test]
fn ipad_gpio_expander_acknowledges_driver_startup() {
    let mut h = harness();
    let gpio = Rc::new(RefCell::new(TCA6408GPIO::default()));
    h.i2c
        .attach_shared(&gpio, TCA6408GPIO::ADDRESS);
    h.start(0x20, 3, 1, None);
    assert_eq!(h.acknowledge(), S5L8930XI2C::STATUS_DONE);
    assert_eq!(h.i2c.read_register(0x20), 0xFF);
    h.start(0x20, 1, 1, Some(&[0xA5]));
    assert_eq!(h.acknowledge(), S5L8930XI2C::STATUS_DONE);
    h.start(0x20, 1, 1, None);
    assert_eq!(h.acknowledge(), S5L8930XI2C::STATUS_DONE);
    assert_eq!(h.i2c.read_register(0x20), 0xA5);
}

#[test]
fn ipad_mikey_reset_and_empty_jack() {
    let mut h = harness();
    let mikey = Rc::new(RefCell::new(CD3282Mikey::new()));
    h.i2c
        .attach_shared(&mikey, CD3282Mikey::ADDRESS);
    h.start(0x39, 1, 1, Some(&[0x80]));
    assert_eq!(h.acknowledge(), S5L8930XI2C::STATUS_DONE);
    h.start(0x39, 4, 1, Some(&[0x21]));
    assert_eq!(h.acknowledge(), S5L8930XI2C::STATUS_DONE);
    let mut m = mikey.borrow_mut();
    assert_eq!(m.read(4, 1), Some(vec![0x21]));
    assert_eq!(m.read(0x8A, 3), Some(vec![0, 0, 0]));
    assert_eq!(m.read(1, 1), Some(vec![0]));
    assert!(m.write(1, &[0x80]));
    assert_eq!(m.read(4, 1), Some(vec![0]));
    assert_eq!(m.read(0x8E, 2), None);
    assert_eq!(m.read(0, -1), None);
    assert!(!m.write(0x0C, &[1]));
    assert!(!m.write(9, &[1, 2]));
}

#[test]
fn ipad_codec_identification_and_register_addressing() {
    let mut codec = CS42L61Codec::new();
    assert_eq!(codec.read(0x81, 3), Some(vec![0x42, 0xA6, 0x10]));
    assert!(codec.write(0x81, &[0, 0, 0]));
    assert_eq!(codec.read(0x81, 3), Some(vec![0x42, 0xA6, 0x10]));
    assert!(codec.write(0xA0, &[0x43, 0x34]));
    assert_eq!(codec.read(0xA0, 2), Some(vec![0x43, 0x34]));
    assert_eq!(codec.read(0x20, 2), Some(vec![0x43, 0x43]));
    assert_eq!(codec.read(0xFF, 2), None);
    assert!(!codec.write(0xFF, &[1, 2]));
    assert_eq!(codec.read(0, -1), None);
    assert_eq!(codec.read(0, 256), None);
}

#[test]
fn gpio_expander_separates_input_output_and_polarity() {
    let mut gpio = TCA6408GPIO::new(0xF0);
    assert_eq!(gpio.read(0, 1), Some(vec![0xF0]));
    assert!(gpio.write(1, &[0xA5]));
    assert_eq!(gpio.read(0, 1), Some(vec![0xF0]));
    assert!(gpio.write(3, &[0xF0]));
    assert_eq!(gpio.read(0, 1), Some(vec![0xF5]));
    assert!(gpio.write(2, &[0xFF]));
    assert_eq!(gpio.read(0, 1), Some(vec![0x05]));
    assert!(gpio.write(0, &[0]));
    assert_eq!(gpio.read(0, 2), Some(vec![0x05, 0x05]));
    assert_eq!(gpio.read(4, 1), None);
    assert_eq!(gpio.read(0, -1), None);
    assert!(!gpio.write(0xFF, &[1]));
    gpio.reset();
    assert_eq!(gpio.read(1, 1), Some(vec![0xFF]));
    assert_eq!(gpio.read(2, 1), Some(vec![0]));
    assert_eq!(gpio.read(3, 1), Some(vec![0xFF]));
}

#[test]
fn gpio_expander_interrupt_clears_on_input_read() {
    let mut gpio = TCA6408GPIO::default();
    let interrupt = Rc::new(Cell::new(false));
    let observed = interrupt.clone();
    gpio.set_interrupt_line = Some(Box::new(move |asserted| observed.set(asserted)));
    gpio.set_inputs(0xFE);
    assert!(interrupt.get());
    assert_eq!(gpio.read(1, 1), Some(vec![0xFF]));
    assert!(interrupt.get());
    assert_eq!(gpio.read(0, 1), Some(vec![0xFE]));
    assert!(!interrupt.get());
    assert!(gpio.write(3, &[0]));
    gpio.set_inputs(0);
    assert!(!interrupt.get());
    assert!(gpio.write(3, &[0xFF]));
    assert!(interrupt.get());
    gpio.set_inputs(0xFE);
    assert!(!interrupt.get());
}

#[test]
fn cs42l59_codec_reports_powered_down_and_masks_address_bit() {
    let mut codec = CS42L59Codec::new();
    assert_eq!(codec.read(0x38, 1), Some(vec![0]));
    assert!(codec.write(0x86, &[0b11]));
    assert_eq!(codec.read(0x86, 1), Some(vec![0b11]));
    assert_eq!(codec.read(0x38, 1), Some(vec![0x08]));
    assert_eq!(codec.read(0xB8, 1), Some(vec![0x08]));
}
