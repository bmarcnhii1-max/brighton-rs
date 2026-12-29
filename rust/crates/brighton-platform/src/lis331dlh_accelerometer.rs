//! Ported from `engine/platform/LIS331DLHAccelerometer.swift`.

use crate::device::BrightonDevice;
use crate::s5l8930x_i2c::I2CDevice;

/// The ST LIS331DLH accelerometer (device tree `i2c2/accelerometer`,
/// address 0x19).
pub struct LIS331DLHAccelerometer {

    registers: [u8; 256],
    gravity: (f64, f64, f64),
    device: BrightonDevice,
}

impl LIS331DLHAccelerometer {
    pub const ADDRESS: u8 = 0x19;
    const WHO_AM_I: u8 = 0x0F;
    const CONTROL2: u8 = 0x21;
    const CONTROL4: u8 = 0x23;
    const STATUS: u8 = 0x27;
    const OUTPUT_X: u8 = 0x28;
    const BOOT: u8 = 1 << 7;
    const ALL_AXES_READY: u8 = 0x0F;
    const BIG_ENDIAN: u8 = 1 << 6;
}

impl Default for LIS331DLHAccelerometer {
    fn default() -> Self {
        Self::new(BrightonDevice::IPodTouch4)
    }
}

impl LIS331DLHAccelerometer {
    pub fn new(device: BrightonDevice) -> Self {
        let mut sensor = Self {
            registers: [0; 256],
            gravity: (0.0, 0.0, 0.0),
            device,
        };
        sensor.registers[Self::WHO_AM_I as usize] = 0x32;
        sensor.registers[0x20] = 0x07;
        sensor.set_orientation(0);
        sensor
    }

    /// The iPod turned `turns` quarter turns counterclockwise from upright.
    pub fn set_orientation(&mut self, turns: i32) {
        let device = match turns.rem_euclid(4) {
            1 => (-1.0, 0.0, 0.0),
            2 => (0.0, 1.0, 0.0),
            3 => (1.0, 0.0, 0.0),
            _ => (0.0, -1.0, 0.0),
        };
        self.set_acceleration(device.0, device.1, device.2);
    }

    /// The reading iOS expects in g along the device's own axes.
    pub fn set_acceleration(&mut self, x: f64, y: f64, z: f64) {
        if self.device == BrightonDevice::IPad1 {
            self.set_gravity(x, -y, z);
        } else {
            self.set_gravity(-y, -x, z);
        }
    }

    /// The acceleration the sensor measures, in g and in the chip's own axes.
    pub fn set_gravity(&mut self, x: f64, y: f64, z: f64) {
        self.gravity = (x, y, z);
    }

    fn sample(&self, axis: usize, full_scale: f64) -> i16 {
        let value = [self.gravity.0, self.gravity.1, self.gravity.2][axis];
        let ratio = (value / full_scale)
            .max(-1.0)
            .min(32767.0 / 32768.0);
        (ratio * 32768.0) as i16
    }
}

impl I2CDevice for LIS331DLHAccelerometer {
    fn read(&mut self, register: u8, count: i32) -> Option<Vec<u8>> {
        if count < 0 {
            return None;
        }
        let control = self.registers[Self::CONTROL4 as usize];
        let full_scale = [2.0, 4.0, 8.0, 8.0][((control >> 4) & 3) as usize];
        Some(
            (0..count as usize)
                .map(|index| {
                    let address = ((register & 0x7F).wrapping_add(index as u8)) & 0x7F;
                    if address == Self::STATUS {
                        return Self::ALL_AXES_READY;
                    }
                    if address < Self::OUTPUT_X || address >= Self::OUTPUT_X + 6 {
                        return self.registers[address as usize];
                    }
                    let word =
                        self.sample(((address - Self::OUTPUT_X) / 2) as usize, full_scale) as u16;
                    let high = address & 1 == 1;
                    let big_endian = control & Self::BIG_ENDIAN != 0;
                    if high != big_endian {
                        (word >> 8) as u8
                    } else {
                        word as u8
                    }
                })
                .collect(),
        )
    }

    fn write(&mut self, register: u8, bytes: &[u8]) -> bool {
        for (index, byte) in bytes.iter().enumerate() {
            let address = (register & 0x7F).wrapping_add(index as u8);
            if address == Self::WHO_AM_I
                || (address >= Self::OUTPUT_X && address < Self::OUTPUT_X + 6)
                || address == Self::STATUS
            {
                continue;
            }
            self.registers[address as usize] = if address == Self::CONTROL2 {
                *byte & !Self::BOOT
            } else {
                *byte
            };
        }
        true
    }
}
