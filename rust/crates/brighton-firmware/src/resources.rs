//! Generated from the Swift resource files in engine/firmware/rootfs (base64 payloads moved to resources/*.bin).

pub mod brighton_apt_resources {
    pub fn wrapper() -> &'static [u8] {
        include_bytes!("../resources/brighton_apt_resources_wrapper.bin")
    }
}

pub mod brighton_apt_resources_ios5 {
    pub fn wrapper() -> &'static [u8] {
        include_bytes!("../resources/brighton_apt_resources_ios5_wrapper.bin")
    }
}

pub mod brighton_ctl_resources {
    pub fn ctl() -> &'static [u8] {
        include_bytes!("../resources/brighton_ctl_resources_ctl.bin")
    }
}

pub mod brighton_ctl_resources_ios5 {
    pub fn ctl() -> &'static [u8] {
        include_bytes!("../resources/brighton_ctl_resources_ios5_ctl.bin")
    }
}

pub mod brighton_ios3_resources {
    pub fn netd() -> &'static [u8] {
        include_bytes!("../resources/brighton_ios3_resources_netd.bin")
    }
    pub fn ctl() -> &'static [u8] {
        include_bytes!("../resources/brighton_ios3_resources_ctl.bin")
    }
    pub fn aptwrap() -> &'static [u8] {
        include_bytes!("../resources/brighton_ios3_resources_aptwrap.bin")
    }
    pub fn syncd() -> &'static [u8] {
        include_bytes!("../resources/brighton_ios3_resources_syncd.bin")
    }
}

pub mod brighton_keys_resources {
    pub fn keys() -> &'static [u8] {
        include_bytes!("../resources/brighton_keys_resources_keys.bin")
    }
}

pub mod brighton_ssh_resources {
    pub fn dropbear() -> &'static [u8] {
        include_bytes!("../resources/brighton_ssh_resources_dropbear.bin")
    }
    pub fn scp() -> &'static [u8] {
        include_bytes!("../resources/brighton_ssh_resources_scp.bin")
    }
}

pub mod brighton_ssh_resources_ios3 {
    pub fn dropbear() -> &'static [u8] {
        include_bytes!("../resources/brighton_ssh_resources_ios3_dropbear.bin")
    }
    pub fn scp() -> &'static [u8] {
        include_bytes!("../resources/brighton_ssh_resources_ios3_scp.bin")
    }
}

pub mod brighton_ssh_resources_ios5 {
    pub fn dropbear() -> &'static [u8] {
        include_bytes!("../resources/brighton_ssh_resources_ios5_dropbear.bin")
    }
    pub fn scp() -> &'static [u8] {
        include_bytes!("../resources/brighton_ssh_resources_ios5_scp.bin")
    }
}

pub mod brighton_trust_resources {
    pub fn helper() -> &'static [u8] {
        include_bytes!("../resources/brighton_trust_resources_helper.bin")
    }
}

pub mod brighton_trust_resources_ios3 {
    pub fn helper() -> &'static [u8] {
        include_bytes!("../resources/brighton_trust_resources_ios3_helper.bin")
    }
}

pub mod brighton_trust_resources_ios5 {
    pub fn helper() -> &'static [u8] {
        include_bytes!("../resources/brighton_trust_resources_ios5_helper.bin")
    }
}

