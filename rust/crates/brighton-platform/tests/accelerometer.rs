use brighton_platform::{BrightonDevice, I2CDevice, LIS331DLHAccelerometer};

fn sample(sensor: &mut LIS331DLHAccelerometer) -> Vec<i16> {
    let bytes = sensor.read(0x28 | 0x80, 6).unwrap();
    (0..6)
        .step_by(2)
        .map(|index| i16::from_le_bytes([bytes[index], bytes[index + 1]]))
        .collect()
}

#[test]
fn orientation_maps_to_chip_axes() {
    let mut sensor = LIS331DLHAccelerometer::default();
    assert_eq!(sensor.read(0x0F, 1).unwrap(), vec![0x32]);
    assert_eq!(sample(&mut sensor), vec![16384, 0, 0]);
    sensor.set_orientation(1);
    assert_eq!(sample(&mut sensor), vec![0, 16384, 0]);
    sensor.set_orientation(2);
    assert_eq!(sample(&mut sensor), vec![-16384, 0, 0]);
    sensor.set_orientation(3);
    assert_eq!(sample(&mut sensor), vec![0, -16384, 0]);
    sensor.set_orientation(4);
    assert_eq!(sample(&mut sensor), vec![16384, 0, 0]);
    assert_eq!(sensor.read(0x27, 1).unwrap(), vec![0x0F]);

    assert!(sensor.write(0x23, &[0x10 | 0x40]));
    assert_eq!(sensor.read(0x28 | 0x80, 2).unwrap(), vec![0x20, 0x00]);
    assert!(sensor.write(0x0F, &[0x00]));
    assert_eq!(sensor.read(0x0F, 1).unwrap(), vec![0x32]);
    assert!(sensor.write(0x28, &[0xFF]));
    assert_eq!(sensor.read(0x28 | 0x80, 2).unwrap(), vec![0x20, 0x00]);
    assert_eq!(sensor.read(0x2D, 2).unwrap().len(), 2);
}

#[test]
fn ipad_uses_its_own_device_tree_axes() {
    let mut sensor = LIS331DLHAccelerometer::new(BrightonDevice::IPad1);
    let expected = [
        [0i16, 16384, 0],
        [-16384, 0, 0],
        [0, -16384, 0],
        [16384, 0, 0],
    ];
    for (turns, gravity) in expected.iter().enumerate() {
        sensor.set_orientation(turns as i32);
        let bytes = sensor.read(0xA8, 6).unwrap();
        let axes: Vec<i16> = (0..6)
            .step_by(2)
            .map(|index| i16::from_le_bytes([bytes[index], bytes[index + 1]]))
            .collect();
        assert_eq!(axes, gravity.to_vec(), "turns {turns}");
    }
    sensor.set_acceleration(0.5, -0.25, -1.0);
    assert_eq!(sensor.read(0xA8, 6).unwrap(), vec![0, 0x20, 0, 0x10, 0, 0xC0]);
}

#[test]
fn acceleration_follows_the_host_sensor() {
    let mut sensor = LIS331DLHAccelerometer::default();
    sensor.set_acceleration(0.0, 0.0, -1.0);
    assert_eq!(sample(&mut sensor), vec![0, 0, -16384]);
    sensor.set_acceleration(0.5, -0.5, 0.0);
    assert_eq!(sample(&mut sensor), vec![8192, -8192, 0]);
    sensor.set_acceleration(-1.0, 0.0, 0.0);
    let turned = sample(&mut sensor);
    sensor.set_orientation(1);
    assert_eq!(sample(&mut sensor), turned);
}
