mod common;

use std::cell::RefCell;
use std::rc::Rc;

use brighton_hooks::{BrightonIOSHaptics, BrightonVibration, HookContext};
use common::TestMemory;

#[derive(Clone)]
enum Value {
    Bool(bool),
    Int(i64),
    Real(f64),
    Str(&'static str),
}

fn add_object(objects: &mut Vec<Vec<u8>>, bytes: Vec<u8>) -> usize {
    objects.push(bytes);
    objects.len() - 1
}

fn add_string(objects: &mut Vec<Vec<u8>>, text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut object = Vec::new();
    if bytes.len() < 15 {
        object.push(0x50 | bytes.len() as u8);
    } else {
        object.push(0x5F);
        object.push(0x10);
        object.push(bytes.len() as u8);
    }
    object.extend_from_slice(bytes);
    add_object(objects, object)
}

fn add_value(objects: &mut Vec<Vec<u8>>, value: &Value) -> usize {
    match value {
        Value::Bool(flag) => add_object(objects, vec![if *flag { 0x09 } else { 0x08 }]),
        Value::Int(integer) => {
            let mut object = vec![0x13];
            object.extend_from_slice(&integer.to_be_bytes());
            add_object(objects, object)
        }
        Value::Real(real) => {
            let mut object = vec![0x23];
            object.extend_from_slice(&real.to_bits().to_be_bytes());
            add_object(objects, object)
        }
        Value::Str(text) => add_string(objects, text),
    }
}

fn plist(pattern: &[Value], intensity: Value) -> Vec<u8> {
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let intensity_index = add_value(&mut objects, &intensity);
    let key_intensity = add_string(&mut objects, "Intensity");
    let key_pattern = add_string(&mut objects, "VibePattern");
    let element_indices: Vec<usize> = pattern
        .iter()
        .map(|value| add_value(&mut objects, value))
        .collect();
    let mut array = Vec::new();
    array.push(0xAF);
    array.push(0x10);
    array.push(element_indices.len() as u8);
    for index in element_indices {
        array.push(index as u8);
    }
    let array_index = add_object(&mut objects, array);
    let dict = vec![
        0xD2,
        key_intensity as u8,
        intensity_index as u8,
        key_pattern as u8,
        array_index as u8,
    ];
    let top_index = add_object(&mut objects, dict);

    let mut data = Vec::new();
    data.extend_from_slice(b"bplist00");
    let mut offsets = Vec::new();
    for object in &objects {
        offsets.push(data.len());
        data.extend_from_slice(object);
    }
    let table_offset = data.len();
    let offset_size = if table_offset <= 0xFF { 1 } else { 2 };
    for offset in offsets {
        if offset_size == 1 {
            data.push(offset as u8);
        } else {
            data.extend_from_slice(&(offset as u16).to_be_bytes());
        }
    }
    let mut trailer = [0u8; 32];
    trailer[6] = offset_size;
    trailer[7] = 1;
    trailer[8..16].copy_from_slice(&(objects.len() as u64).to_be_bytes());
    trailer[16..24].copy_from_slice(&(top_index as u64).to_be_bytes());
    trailer[24..32].copy_from_slice(&(table_offset as u64).to_be_bytes());
    data.extend_from_slice(&trailer);
    data
}

fn bools_and_ms(pairs: &[(bool, i64)]) -> Vec<Value> {
    let mut values = Vec::new();
    for &(enabled, duration) in pairs {
        values.push(Value::Bool(enabled));
        values.push(Value::Int(duration));
    }
    values
}

#[test]
fn pattern_preserves_silence_duration_and_intensity() {
    let request = BrightonVibration::decode(&plist(
        &bools_and_ms(&[(true, 200), (false, 100), (true, 500)]),
        Value::Real(0.5),
    ))
    .unwrap();
    assert_eq!(request.durations, vec![200, 100, 500]);
    assert_eq!(request.amplitudes, vec![128, 0, 128]);

    let silent_then_long = BrightonVibration::decode(&plist(
        &[
            Value::Bool(false),
            Value::Int(0),
            Value::Bool(true),
            Value::Int(10000),
        ],
        Value::Int(1),
    ))
    .unwrap();
    assert_eq!(silent_then_long.durations, vec![10000]);
    assert_eq!(silent_then_long.amplitudes, vec![255]);

    let thirty_two = vec![(true, 1i64); 32];
    let many = BrightonVibration::decode(&plist(&bools_and_ms(&thirty_two), Value::Int(1)))
        .unwrap();
    assert_eq!(many.durations.len(), 32);
}

#[test]
fn malformed_and_excessive_patterns_are_rejected() {
    let invalid_patterns: Vec<Vec<Value>> = vec![
        vec![],
        vec![Value::Bool(true)],
        vec![Value::Int(1), Value::Int(10)],
        vec![Value::Bool(true), Value::Bool(true)],
        vec![Value::Bool(true), Value::Int(-1)],
        vec![Value::Bool(true), Value::Int(0)],
        vec![Value::Bool(true), Value::Real(1.5)],
        vec![Value::Bool(true), Value::Int(10001)],
        vec![
            Value::Bool(true),
            Value::Int(9999),
            Value::Bool(false),
            Value::Int(2),
        ],
        bools_and_ms(&vec![(true, 1i64); 33]),
    ];
    for pattern in invalid_patterns {
        assert!(
            BrightonVibration::decode(&plist(&pattern, Value::Int(1))).is_err(),
            "pattern should be rejected"
        );
    }
    for intensity in [
        Value::Int(-1),
        Value::Real(1.1),
        Value::Bool(true),
        Value::Str("1"),
    ] {
        assert!(
            BrightonVibration::decode(&plist(
                &[Value::Bool(true), Value::Int(10)],
                intensity
            ))
            .is_err()
        );
    }
    assert!(BrightonVibration::decode(&[]).is_err());
    assert!(BrightonVibration::decode(&vec![0u8; 65537]).is_err());
}

#[test]
fn xml_plists_decode_too() {
    let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>VibePattern</key><array><true/><integer>200</integer><false/><integer>100</integer><true/><integer>50</integer></array>
<key>Intensity</key><real>0.5</real>
</dict></plist>"#;
    let vibration = BrightonVibration::decode(xml).unwrap();
    assert_eq!(vibration.durations, vec![200, 100, 50]);
    assert_eq!(vibration.amplitudes, vec![128, 0, 128]);
}

#[test]
fn validated_ios_calls_reach_host_without_changing_other_sounds() {
    let memory = TestMemory::zero(0x20000);
    let slide = 0x1000u32.wrapping_sub(BrightonIOSHaptics::PLAY_ADDRESS);
    let play = BrightonIOSHaptics::PLAY_ADDRESS.wrapping_add(slide);
    let stop = BrightonIOSHaptics::STOP_ADDRESS.wrapping_add(slide);
    memory.write_bytes(play, &BrightonIOSHaptics::PLAY_SIGNATURE);
    memory.write_bytes(stop, &BrightonIOSHaptics::PLAY_SIGNATURE);
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let errors = Rc::new(RefCell::new(Vec::new()));
    let emitted_hook = emitted.clone();
    let errors_hook = errors.clone();
    let mut ctx = HookContext::with_memory(memory.clone());
    BrightonIOSHaptics::install(
        &mut ctx,
        slide,
        move |vibration| emitted_hook.borrow_mut().push(vibration),
        move |message| errors_hook.borrow_mut().push(message.to_string()),
    );
    ctx.cpsr.set_thumb_state(true);
    ctx.registers[0] = 4095;
    assert!(!ctx.invoke_native(play).unwrap());
    assert_eq!(*emitted.borrow(), vec![BrightonVibration::pulse()]);

    ctx.registers[0] = 1007;
    assert!(!ctx.invoke_native(play).unwrap());
    assert_eq!(emitted.borrow().len(), 1);

    let data = plist(
        &bools_and_ms(&[(true, 200), (false, 100), (true, 50)]),
        Value::Int(1),
    );
    memory.write_bytes(0x3FF0, &data);
    ctx.registers[2] = 0x3FF0;
    ctx.registers[3] = data.len() as u32;
    assert!(!ctx.invoke_native(play).unwrap());
    assert_eq!(
        emitted.borrow().last().unwrap().durations,
        vec![200, 100, 50]
    );
    assert_eq!(
        emitted.borrow().last().unwrap().amplitudes,
        vec![255, 0, 255]
    );

    ctx.registers[0] = 4095;
    assert!(!ctx.invoke_native(stop).unwrap());
    assert_eq!(emitted.borrow().last().unwrap(), &BrightonVibration::cancel());

    memory.write_byte(0, play);
    assert!(!ctx.invoke_native(play).unwrap());
    assert!(!ctx.has_native(play));
    assert_eq!(errors.borrow().len(), 1);
}
