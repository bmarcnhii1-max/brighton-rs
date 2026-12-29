use brighton_cpu::armv7::{Access, ArmV7Mmu, Cp15State};
use brighton_memory::{FlatPhysicalMemory, MemoryAccessError, MemoryBus, TranslationFaultReason};

const TABLE_BASE: u32 = 0x4000;
const MEMORY_SIZE: usize = 0x30000;

fn make_memory_and_cp15(ttbr0: u32, dacr: u32) -> (FlatPhysicalMemory, Cp15State) {
    let memory = FlatPhysicalMemory::new(MEMORY_SIZE, 0);
    let mut cp15 = Cp15State::new();
    cp15.write(15, 0, 2, 0, 0, ttbr0); // TTBR0
    cp15.write(15, 0, 2, 0, 2, 0); // TTBCR, N=0
    cp15.write(15, 0, 3, 0, 0, dacr); // DACR
    (memory, cp15)
}

fn make_default() -> (FlatPhysicalMemory, Cp15State) {
    make_memory_and_cp15(TABLE_BASE, 0b01)
}

/// Exercises `ArmV7Mmu::translate` directly against a real
/// `FlatPhysicalMemory` holding hand-built (but Python-verified, see the
/// comment on each test) short-descriptor translation tables, the same
/// format the real iPod4,1 6.1.6 kernel's own boot code builds (confirmed
/// via `llvm-objdump` around 0x80086184-0x800861f4, which zero-fills a
/// 16KB first-level table and then fills it with 1MB identity-mapped
/// section descriptors before ever setting SCTLR.M)
#[test]
fn test_translates_identity_mapped_section() {
    let (mut memory, cp15) = make_default();
    // VA 0x00100004, index 1: full-RW section descriptor mapping
    // 0x00100000 -> 0x00100000 (identity)
    memory.write_word32(0x0010_0C02, 0x4004).unwrap();

    let pa = ArmV7Mmu::translate_privileged(0x0010_0004, Access::Read, &cp15, &mut memory)
        .unwrap();
    assert_eq!(pa, 0x0010_0004);
}

#[test]
fn test_translates_non_identity_section_to_a_different_physical_base() {
    // Proves this is a real table walk, not an accidental VA
    // passthrough: VA 0x00200048 (index 2) maps to physical base
    // 0x00500000, a different region entirely
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0050_0C02, 0x4008).unwrap();

    let pa = ArmV7Mmu::translate_privileged(0x0020_0048, Access::Read, &cp15, &mut memory)
        .unwrap();
    assert_eq!(pa, 0x0050_0048);
}

#[test]
fn test_missing_first_level_descriptor_throws_translation_fault() {
    let (mut memory, cp15) = make_default();
    // Index 7's slot (0x401c) is never written, so it's zero: type
    // bits [1:0] == 0b00, the fault encoding
    let err = ArmV7Mmu::translate_privileged(0x0070_0000, Access::Read, &cp15, &mut memory)
        .expect_err("expected translation fault");
    assert!(
        matches!(err, MemoryAccessError::TranslationFault { .. }),
        "Expected .translationFault, got {err:?}"
    );
    assert_eq!(
        err,
        MemoryAccessError::TranslationFault {
            virtual_address: 0x0070_0000,
            reason: TranslationFaultReason::SectionTranslation,
            is_write: false,
        }
    );
}

#[test]
fn test_domain_no_access_throws_fault() {
    // Domain 1's section (index 3) is client-accessible with full AP,
    // but DACR only grants domain 0, domain 1 defaults to "no
    // access" (0b00), so this must fault regardless of the AP bits
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0030_0C22, 0x400c).unwrap();

    let err = ArmV7Mmu::translate_privileged(0x0030_0000, Access::Read, &cp15, &mut memory)
        .expect_err("expected translation fault");
    assert!(
        matches!(err, MemoryAccessError::TranslationFault { .. }),
        "Expected .translationFault, got {err:?}"
    );
    assert_eq!(
        err,
        MemoryAccessError::TranslationFault {
            virtual_address: 0x0030_0000,
            reason: TranslationFaultReason::DomainFault { is_page: false },
            is_write: false,
        }
    );
}

#[test]
fn test_manager_domain_bypasses_ap_check_even_with_no_access_bits() {
    // Domain 2's section has AP == 0b000 (no access under the normal
    // client check), but DACR sets domain 2 to "manager" (0b11),
    // which real hardware defines as bypassing the AP check entirely
    let (mut memory, cp15) = make_memory_and_cp15(TABLE_BASE, 0b01 | (0b11 << 4));
    memory.write_word32(0x0040_0042, 0x4010).unwrap();

    let pa = ArmV7Mmu::translate_privileged(0x0040_0000, Access::Write, &cp15, &mut memory)
        .unwrap();
    assert_eq!(pa, 0x0040_0000);
}

#[test]
fn test_write_to_read_only_section_throws_permission_fault_but_read_succeeds() {
    // APX=1, AP=01: privileged read-only
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0050_8402, 0x4014).unwrap();

    let pa = ArmV7Mmu::translate_privileged(0x0050_0000, Access::Read, &cp15, &mut memory)
        .unwrap();
    assert_eq!(pa, 0x0050_0000);

    let err = ArmV7Mmu::translate_privileged(0x0050_0000, Access::Write, &cp15, &mut memory)
        .expect_err("expected translation fault");
    assert!(
        matches!(err, MemoryAccessError::TranslationFault { .. }),
        "Expected .translationFault, got {err:?}"
    );
    assert_eq!(
        err,
        MemoryAccessError::TranslationFault {
            virtual_address: 0x0050_0000,
            reason: TranslationFaultReason::PermissionFault { is_page: false },
            is_write: true,
        }
    );
}

#[test]
fn test_execute_from_xn_section_throws_permission_fault_but_read_succeeds() {
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0060_0C12, 0x4018).unwrap(); // full RW, XN set (bit4)

    let pa = ArmV7Mmu::translate_privileged(0x0060_0000, Access::Read, &cp15, &mut memory)
        .unwrap();
    assert_eq!(pa, 0x0060_0000);

    let err = ArmV7Mmu::translate_privileged(0x0060_0000, Access::Execute, &cp15, &mut memory)
        .expect_err("expected translation fault");
    assert!(
        matches!(err, MemoryAccessError::TranslationFault { .. }),
        "Expected .translationFault, got {err:?}"
    );
    assert_eq!(
        err,
        MemoryAccessError::TranslationFault {
            virtual_address: 0x0060_0000,
            reason: TranslationFaultReason::PermissionFault { is_page: false },
            is_write: false,
        }
    );
}

#[test]
fn test_small_page_translation() {
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0000_8001, 0x4020).unwrap(); // first-level: page table at 0x8000, domain 0
    memory.write_word32(0x0090_0032, 0x8000).unwrap(); // second-level: small page, base 0x00900000, full RW

    let pa = ArmV7Mmu::translate_privileged(0x0080_0abc, Access::Read, &cp15, &mut memory)
        .unwrap();
    assert_eq!(pa, 0x0090_0abc);
}

#[test]
fn test_large_page_translation() {
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0000_8401, 0x4024).unwrap(); // first-level: page table at 0x8400
    memory.write_word32(0x00A1_0031, 0x8400).unwrap(); // second-level: large (64KB) page, base 0x00A10000

    let pa = ArmV7Mmu::translate_privileged(0x0090_0abc, Access::Read, &cp15, &mut memory)
        .unwrap();
    assert_eq!(pa, 0x00A1_0abc);
}

#[test]
fn test_page_not_present_throws_translation_fault() {
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0000_8001, 0x4020).unwrap(); // first-level: page table at 0x8000
    // second-level entry at 0x8000 is never written (stays 0 = fault)

    let err = ArmV7Mmu::translate_privileged(0x0080_0000, Access::Read, &cp15, &mut memory)
        .expect_err("expected translation fault");
    assert!(
        matches!(err, MemoryAccessError::TranslationFault { .. }),
        "Expected .translationFault, got {err:?}"
    );
    assert_eq!(
        err,
        MemoryAccessError::TranslationFault {
            virtual_address: 0x0080_0000,
            reason: TranslationFaultReason::PageTranslation,
            is_write: false,
        }
    );
}

#[test]
fn test_ttbr0_and_ttbr1_are_selected_by_ttbcr_split() {
    // N=2: VAs with their top 2 bits clear use TTBR0 (a smaller,
    // 4KB-aligned 1024-entry table); everything else uses TTBR1 (the
    // full 16KB, 4096-entry table)
    let mut memory = FlatPhysicalMemory::new(0x30000, 0);
    let mut cp15 = Cp15State::new();
    cp15.write(15, 0, 2, 0, 0, 0x1_0000); // TTBR0
    cp15.write(15, 0, 2, 0, 1, 0x2_0000); // TTBR1
    cp15.write(15, 0, 2, 0, 2, 2); // TTBCR, N=2
    cp15.write(15, 0, 3, 0, 0, 0b01); // DACR domain 0 = client

    memory.write_word32(0x0000_0C02, 0x1_0000).unwrap(); // TTBR0 table, index 0: identity-map 0x00000000
    memory.write_word32(0xC000_0C02, 0x2_3000).unwrap(); // TTBR1 table, index 0xC00: identity-map 0xC0000000

    let low_pa = ArmV7Mmu::translate_privileged(0x0000_0004, Access::Read, &cp15, &mut memory)
        .unwrap();
    assert_eq!(low_pa, 0x0000_0004);

    let high_pa = ArmV7Mmu::translate_privileged(0xC000_0004, Access::Read, &cp15, &mut memory)
        .unwrap();
    assert_eq!(high_pa, 0xC000_0004);
}

fn fault(
    body: impl FnOnce() -> Result<u32, MemoryAccessError>,
) -> Option<(TranslationFaultReason, bool)> {
    match body() {
        Ok(_) => None,
        Err(MemoryAccessError::TranslationFault {
            reason, is_write, ..
        }) => Some((reason, is_write)),
        Err(_) => None,
    }
}

#[test]
fn test_section_permission_fault_reports_section_level_and_write() {
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0050_8402, 0x4014).unwrap(); // APX=1, AP=01: privileged read-only section
    let result = fault(|| {
        ArmV7Mmu::translate_privileged(0x0050_0000, Access::Write, &cp15, &mut memory)
    })
    .expect("expected a translation fault");
    assert_eq!(
        result.0,
        TranslationFaultReason::PermissionFault { is_page: false }
    );
    assert_eq!(result.1, true);
}

#[test]
fn test_small_page_permission_fault_reports_page_level() {
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0000_8001, 0x4020).unwrap(); // first-level: page table at 0x8000
    memory.write_word32(0x0090_0212, 0x8000).unwrap(); // small page, APX=1 AP=01: read-only
    ArmV7Mmu::translate_privileged(0x0080_0000, Access::Read, &cp15, &mut memory)
        .expect("read should succeed");
    let result = fault(|| {
        ArmV7Mmu::translate_privileged(0x0080_0000, Access::Write, &cp15, &mut memory)
    })
    .expect("expected a translation fault");
    assert_eq!(
        result.0,
        TranslationFaultReason::PermissionFault { is_page: true }
    );
    assert_eq!(result.1, true);
}

/// a missing second-level entry under a no-access domain is a page
/// *translation* fault: translation faults outrank domain faults
#[test]
fn test_missing_page_under_no_access_domain_is_translation_not_domain_fault() {
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0000_8021, 0x4020).unwrap(); // page table at 0x8000, domain 1 (no access in DACR)
    let result = fault(|| {
        ArmV7Mmu::translate_privileged(0x0080_0000, Access::Read, &cp15, &mut memory)
    })
    .expect("expected a translation fault");
    assert_eq!(result.0, TranslationFaultReason::PageTranslation);
    assert_eq!(result.1, false);
}

#[test]
fn test_present_page_under_no_access_domain_is_page_domain_fault() {
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0000_8021, 0x4020).unwrap(); // page table at 0x8000, domain 1 (no access in DACR)
    memory.write_word32(0x0090_0032, 0x8000).unwrap(); // valid small page
    let result = fault(|| {
        ArmV7Mmu::translate_privileged(0x0080_0000, Access::Read, &cp15, &mut memory)
    })
    .expect("expected a translation fault");
    assert_eq!(
        result.0,
        TranslationFaultReason::DomainFault { is_page: true }
    );
}

/// User-mode accesses get the user half of Table B3-8: AP 001 is
/// privileged-only, AP 010 is read-only for user code (how read-only
/// and copy-on-write user pages fault on write)
#[test]
fn test_user_permissions_follow_table_b38() {
    let (mut memory, cp15) = make_default();
    memory.write_word32(0x0010_0402, 0x4004).unwrap(); // AP 001: privileged RW, user none
    memory.write_word32(0x0020_0802, 0x4008).unwrap(); // AP 010: privileged RW, user RO

    assert_eq!(
        ArmV7Mmu::translate_privileged(0x0010_0000, Access::Read, &cp15, &mut memory).unwrap(),
        0x0010_0000
    );
    assert!(ArmV7Mmu::translate(0x0010_0000, Access::Read, &cp15, &mut memory, false).is_err());

    assert_eq!(
        ArmV7Mmu::translate(0x0020_0000, Access::Read, &cp15, &mut memory, false).unwrap(),
        0x0020_0000
    );
    assert_eq!(
        ArmV7Mmu::translate_privileged(0x0020_0000, Access::Write, &cp15, &mut memory).unwrap(),
        0x0020_0000
    );
    let err = ArmV7Mmu::translate(0x0020_0000, Access::Write, &cp15, &mut memory, false)
        .expect_err("expected write permission fault");
    assert!(
        matches!(
            err,
            MemoryAccessError::TranslationFault {
                reason: TranslationFaultReason::PermissionFault { .. },
                is_write: true,
                ..
            }
        ),
        "Expected a write permission fault, got {err:?}"
    );
    assert_eq!(
        err,
        MemoryAccessError::TranslationFault {
            virtual_address: 0x0020_0000,
            reason: TranslationFaultReason::PermissionFault { is_page: false },
            is_write: true,
        }
    );
}
