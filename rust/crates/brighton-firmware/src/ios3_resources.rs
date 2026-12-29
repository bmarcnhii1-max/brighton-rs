//! Glue over the generated iOS 3 resource payloads (port of
//! `BrightonIOS3Resources.swift`).

use crate::resources::brighton_ios3_resources;

pub fn netd() -> &'static [u8] {
    brighton_ios3_resources::netd()
}

pub fn ctl() -> &'static [u8] {
    brighton_ios3_resources::ctl()
}

pub fn aptwrap() -> &'static [u8] {
    brighton_ios3_resources::aptwrap()
}

pub fn syncd() -> &'static [u8] {
    brighton_ios3_resources::syncd()
}
