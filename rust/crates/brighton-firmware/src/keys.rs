//! AES key/IV sets for Brighton's reference firmwares (ported from
//! `ReferenceFirmwareKeys.swift`). Published research keys for decade-old
//! end-of-life firmware builds; see the Swift source for provenance.

fn decode_hex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).expect("valid hex constant"))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentKey {
    pub key: Vec<u8>,
    pub iv: Vec<u8>,
}

impl ComponentKey {
    fn from_hex(key: &str, iv: &str) -> Self {
        Self {
            key: decode_hex(key),
            iv: decode_hex(iv),
        }
    }
}

/// What one firmware needs decrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySet {
    pub kernelcache: ComponentKey,
    pub device_tree: ComponentKey,
    pub apple_logo: ComponentKey,
    pub root_filesystem: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    IPodTouch4,
    IPad1,
    IPodTouch3,
}

/// Published research: https://theapplewiki.com/wiki/Keys:Northstar_7C145_(iPod3,1)
fn ipod_touch3() -> KeySet {
    KeySet {
        kernelcache: ComponentKey::from_hex(
            "b5cad03239fb583c706b685d331a0b614df85803dc63fb1d68580b510577f1eb",
            "faa718b1c6dc3319fa0df19c3c41e880",
        ),
        device_tree: ComponentKey::from_hex(
            "65daafbec249d58f8f2d78589f66877113bb79e3ba912ccf18d9941bf0f64a74",
            "eb6f0478ac0b4a902cce8bebf77afa8a",
        ),
        apple_logo: ComponentKey::from_hex(
            "944f693cea373bc909edf482a0a1f2f749c8cb7658e6b2e790678605dbddfce2",
            "a0477fb8cc00e9109b53b628370c3cdb",
        ),
        root_filesystem: decode_hex(
            "de14c16e21ad5bb12fe572ca9400d29a4443ff208ec49c120ad72d6c3269fd5553047cdd",
        ),
    }
}

/// iPod4,1 10B500 (from TheAppleWiki, CC BY-SA).
fn ipod_touch4() -> KeySet {
    KeySet {
        kernelcache: ComponentKey::from_hex(
            "9ad44a5686bfb9604cf9a519fd6b6ad3e443184d00052fc2291d442363f94863",
            "d8ab4ff8b9e5c9af89b7c77842eb80bb",
        ),
        device_tree: ComponentKey::from_hex(
            "fd12079909ae24b2f8140720854608d12c066def4dc07b66f142259d2970426c",
            "830c518baddc2e82ad27de186a56e451",
        ),
        apple_logo: ComponentKey::from_hex(
            "8d9f7126748e6912b60b74bd0d669614e23d1adf523bfa2f6af00c276891412e",
            "4070df5cdaba5b0cec11767d0dc62b41",
        ),
        root_filesystem: decode_hex(
            "7fc7156c452e9c6d05983c5286c2ffd51a305c4bd61a7a5161a567b3b5ef88e1ff786ee9",
        ),
    }
}

/// iPad1,1 9B206 (ipsw.me keys api).
fn ipad1() -> KeySet {
    KeySet {
        kernelcache: ComponentKey::from_hex(
            "fc6733108c9bd4b2179257102f81998089437c2c58cbdb8752fd40a442bd9434",
            "140984858e5c7fe245a43596f5370a0e",
        ),
        device_tree: ComponentKey::from_hex(
            "50208af7c2de617854635fb4fc4eaa8cddab0e9035ea25abf81b0fa8b0b5654f",
            "e0a3aa63dae431e573c9827dd3636dd1",
        ),
        apple_logo: ComponentKey::from_hex(
            "91ec6f799f12ce876fbe8bbf8de0b998fcf358ca5001af7f3016a7d782576617",
            "4237068c8dd229ab98c63c5ef8d229bc",
        ),
        root_filesystem: decode_hex(
            "f7bb9fd8aa3102484ab9c847dacfd3d73f1f430acb49ed7a422226f2410acee17664c91b",
        ),
    }
}

pub fn keys(device: DeviceKind) -> KeySet {
    match device {
        DeviceKind::IPodTouch3 => ipod_touch3(),
        DeviceKind::IPad1 => ipad1(),
        DeviceKind::IPodTouch4 => ipod_touch4(),
    }
}
