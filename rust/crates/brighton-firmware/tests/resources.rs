use brighton_firmware::resources;

#[test]
fn bundled_resource_payloads_are_present() {
    assert!(resources::brighton_apt_resources::wrapper().len() > 1000);
    assert!(resources::brighton_apt_resources_ios5::wrapper().len() > 1000);
    assert!(resources::brighton_ctl_resources::ctl().len() > 1000);
    assert!(resources::brighton_ctl_resources_ios5::ctl().len() > 1000);
    assert!(resources::brighton_ios3_resources::netd().len() > 1000);
    assert!(resources::brighton_ios3_resources::ctl().len() > 1000);
    assert!(resources::brighton_ios3_resources::aptwrap().len() > 1000);
    assert!(resources::brighton_ios3_resources::syncd().len() > 1000);
    assert!(resources::brighton_keys_resources::keys().len() > 1000);
    assert_eq!(resources::brighton_ssh_resources::dropbear().len(), 257040);
    assert_eq!(resources::brighton_ssh_resources::scp().len(), 79392);
    assert!(resources::brighton_ssh_resources_ios3::dropbear().len() > 1000);
    assert!(resources::brighton_ssh_resources_ios5::dropbear().len() > 1000);
    assert!(resources::brighton_trust_resources::helper().len() > 1000);
    assert!(resources::brighton_trust_resources_ios3::helper().len() > 1000);
    assert!(resources::brighton_trust_resources_ios5::helper().len() > 1000);
}
