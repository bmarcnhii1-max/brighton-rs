use brighton_cpu_dbt::tlb_refill::{TlbState, EXECUTE, READ, WRITE};

const RAM_BASE: u32 = 0x4000_0000;
const RAM_LENGTH: usize = 8 << 20;
const ENTRIES: usize = 64;

struct Random {
    state: u64,
}

impl Random {
    fn next(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.state >> 33) as u32
    }

    fn below(&mut self, limit: u32) -> u32 {
        self.next() % limit
    }
}

fn field(value: u32, high: u32, low: u32) -> u32 {
    (value >> low) & ((1u32 << (high - low + 1)) - 1)
}

fn bit(value: u32, index: u32) -> bool {
    (value >> index) & 1 != 0
}

fn write_word(ram: &mut [u8], address: u32, value: u32) {
    let offset = (address.wrapping_sub(RAM_BASE)) as usize;
    ram[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn read_word(ram: &[u8], ram_length: u32, address: u32) -> Option<u32> {
    let offset = address.wrapping_sub(RAM_BASE);
    if (offset as usize) + 4 > ram.len() || offset > ram_length.saturating_sub(4) {
        return None;
    }
    let offset = offset as usize;
    Some(u32::from_le_bytes([
        ram[offset],
        ram[offset + 1],
        ram[offset + 2],
        ram[offset + 3],
    ]))
}

fn target(random: &mut Random, alignment: u32) -> u32 {
    let inside = random.below(5) != 0;
    let physical = if inside {
        RAM_BASE + random.below(RAM_LENGTH as u32)
    } else {
        random.next()
    };
    physical & !(alignment - 1)
}

fn fill_tables(ram: &mut [u8], random: &mut Random) -> (u32, u32) {
    let ttbr0 = RAM_BASE + 0x4000;
    let ttbr1 = RAM_BASE + 0x8000;
    let second_level = RAM_BASE + 0x10000;
    let mut next_second = second_level;
    for table in [ttbr0, ttbr1] {
        for index in 0..4096u32 {
            let mut descriptor: u32;
            match random.below(8) {
                0 | 1 => descriptor = 0,
                2..=4 => {
                    descriptor = target(random, 0x10_0000)
                        | 0b10
                        | (random.below(16) << 5)
                        | (random.below(4) << 10)
                        | (random.below(2) << 15)
                        | (random.below(2) << 4);
                    if random.below(6) == 0 {
                        descriptor = (descriptor & !0xFF_FFFF) | (1 << 18);
                    }
                }
                5 | 6 => {
                    if next_second + 0x400 <= RAM_BASE + RAM_LENGTH as u32 {
                        descriptor = next_second | 0b01 | (random.below(16) << 5);
                        for second in 0..256u32 {
                            let entry = match random.below(5) {
                                0 => 0,
                                1 => target(random, 0x1_0000)
                                    | 0b01
                                    | (random.below(4) << 4)
                                    | (random.below(2) << 9)
                                    | (random.below(2) << 15),
                                _ => target(random, 0x1000)
                                    | 0b10
                                    | (random.below(4) << 4)
                                    | (random.below(2) << 9)
                                    | random.below(2),
                            };
                            write_word(ram, next_second + second * 4, entry);
                        }
                        next_second += 0x400;
                    } else {
                        descriptor = 0;
                    }
                }
                _ => descriptor = 0b11,
            }
            write_word(ram, table + index * 4, descriptor);
        }
    }
    (ttbr0, ttbr1)
}

/// the Swift ARMv7MMU walk, as an independent reference
fn reference_translate(
    ram: &[u8],
    ttbcr: u32,
    ttbr0: u32,
    ttbr1: u32,
    dacr: u32,
    privileged: bool,
    address: u32,
    access: u32,
) -> Option<u32> {
    let n = field(ttbcr, 2, 0);
    let use_ttbr1 = n > 0 && (address >> (32 - n)) != 0;
    let ttbr = if use_ttbr1 { ttbr1 } else { ttbr0 };
    let effective_n = if use_ttbr1 { 0 } else { n };
    let index_bits = 12 - effective_n;
    let table_base = ttbr & !((1u32 << (14 - effective_n)) - 1);
    let first_index = (address >> 20) & ((1u32 << index_bits) - 1);
    let first = read_word(ram, RAM_LENGTH as u32, table_base.wrapping_add(first_index << 2))?;
    match first & 0b11 {
        0b00 | 0b11 => None,
        0b01 => {
            let second_base = first & 0xFFFF_FC00;
            let second_index = field(address, 19, 12);
            let second = read_word(ram, RAM_LENGTH as u32, second_base.wrapping_add(second_index << 2))?;
            if second & 0b11 == 0b00 {
                return None;
            }
            let is_large = second & 0b11 == 0b01;
            if check_permissions(first, second, ram, dacr, privileged, access, true, is_large) == false {
                return None;
            }
            Some(if is_large {
                (second & 0xFFFF_0000) | (address & 0x0000_FFFF)
            } else {
                (second & 0xFFFF_F000) | (address & 0x0000_0FFF)
            })
        }
        _ => {
            if check_permissions(first, 0, ram, dacr, privileged, access, false, false) == false {
                return None;
            }
            Some(if bit(first, 18) {
                (first & 0xFF00_0000) | (address & 0x00FF_FFFF)
            } else {
                (first & 0xFFF0_0000) | (address & 0x000F_FFFF)
            })
        }
    }
}

fn check_permissions(
    first: u32,
    second: u32,
    _ram: &[u8],
    dacr: u32,
    privileged: bool,
    access: u32,
    is_page: bool,
    is_large: bool,
) -> bool {
    let domain = field(first, 8, 5);
    let mode = (dacr >> (domain * 2)) & 0b11;
    let check_ap = match mode {
        0b11 => false,
        0b01 => true,
        _ => return false,
    };
    if !check_ap {
        return true;
    }
    let ap = if is_page {
        (field(second, 9, 9) << 2) | field(second, 5, 4)
    } else {
        (field(first, 15, 15) << 2) | field(first, 11, 10)
    };
    let execute_never = if is_page {
        if is_large {
            bit(second, 15)
        } else {
            bit(second, 0)
        }
    } else {
        bit(first, 4)
    };
    if ap == 0b000 || ap == 0b100 {
        return false;
    }
    if !privileged && (ap == 0b001 || ap == 0b101) {
        return false;
    }
    if access == EXECUTE && execute_never {
        return false;
    }
    let read_only = if privileged {
        ap == 0b101 || ap == 0b110 || ap == 0b111
    } else {
        ap != 0b011
    };
    !(access == WRITE && read_only)
}

#[test]
fn walk_and_refill_agree_with_the_swift_walk() {
    let mut random = Random { state: 0x5EED };
    let mut compared = 0u64;
    let mut successes = 0u64;
    let mut refused_by_ram_or_code = 0u64;
    let rounds = 6;
    let iterations = 4000;
    let bitmap_words = (RAM_LENGTH >> 12) / 64;
    for round in 0..rounds {
        let mut ram = vec![0u8; RAM_LENGTH];
        let (ttbr0, ttbr1) = fill_tables(&mut ram, &mut random);
        let mut code_pages = vec![0u64; bitmap_words];
        for word in &mut code_pages {
            *word = if (random.next() & random.next()) == 0 {
                (u64::from(random.next()) << 32) | u64::from(random.next())
            } else {
                0
            };
        }
        let dacr = random.next()
            & if round % 3 == 0 {
                0x5555_5555
            } else {
                0xFFFF_FFFF
            };
        let mut tlb = TlbState::new(
            ENTRIES as u32,
            RAM_BASE,
            RAM_LENGTH as u32,
            ram,
            code_pages.clone(),
        );
        for _ in 0..iterations {
            let ttbcr = random.below(8);
            let privileged = random.below(2) == 1;
            let asid_mix = random.next() >> 20;
            let asid_tag = ((ttbcr & 7) << 9) | (random.below(256) << 1) | 1;
            let kind = random.below(3);
            let address = if random.below(3) == 0 {
                random.next()
            } else {
                (random.below(4096) << 20) | (random.next() & 0xF_FFFF)
            };
            tlb.ttbr0 = ttbr0;
            tlb.ttbr1 = ttbr1;
            tlb.ttbcr = ttbcr;
            tlb.dacr = dacr;
            tlb.asid_mix = asid_mix;
            tlb.asid_tag = asid_tag;
            tlb.privileged = u32::from(privileged);
            for bank in 0..3 {
                for slot in 0..ENTRIES {
                    tlb.tags[bank][slot] = 0xDEAD_0001u32.wrapping_add((bank * 1000 + slot) as u32);
                    tlb.pages[bank][slot] = 0xBEEF_0000u32.wrapping_add((bank * 1000 + slot) as u32);
                    tlb.hosts[bank][slot] = Some((0x1000 + bank * 100 + slot) as u32);
                }
            }
            let sentinel_tags: [Vec<u32>; 3] = tlb.tags.clone();
            let sentinel_pages: [Vec<u32>; 3] = tlb.pages.clone();
            let sentinel_hosts: [Vec<Option<u32>>; 3] = tlb.hosts.clone();

            let expected = reference_translate(
                &tlb.ram,
                ttbcr,
                ttbr0,
                ttbr1,
                dacr,
                privileged,
                address,
                kind,
            );
            let result = tlb.refill(address, kind);
            compared += 1;
            let slot = (((address >> 12) ^ asid_mix) & (ENTRIES as u32 - 1)) as usize;
            let expected = match expected {
                None => {
                    assert_eq!(result, 0, "a walk that faults must not refill");
                    assert_eq!(tlb.tags, sentinel_tags);
                    continue;
                }
                Some(physical) => physical,
            };
            successes += 1;
            let page = expected & 0xFFFF_F000;
            let in_ram = page.wrapping_sub(RAM_BASE) <= RAM_LENGTH as u32 - 0x1000;
            let page_index = ((expected.wrapping_sub(RAM_BASE)) >> 12) as usize;
            let is_code = in_ram
                && code_pages[page_index >> 6] & (1u64 << (page_index & 63)) != 0;
            let usable = in_ram && !(kind == WRITE && is_code);
            assert_eq!(
                result,
                u32::from(kind == EXECUTE || usable),
                "usability kind {kind} physical {expected:08x}"
            );
            if !(kind == EXECUTE || usable) {
                refused_by_ram_or_code += 1;
            }
            assert_eq!(
                tlb.tags[kind as usize][slot],
                (address & 0xFFFF_F000) | asid_tag
            );
            assert_eq!(tlb.pages[kind as usize][slot], page);
            let expected_host = if usable {
                Some(page.wrapping_sub(RAM_BASE))
            } else {
                None
            };
            assert_eq!(tlb.hosts[kind as usize][slot], expected_host);
            for bank in 0..3 {
                for other in 0..ENTRIES {
                    if !(bank == kind as usize && other == slot) {
                        assert_eq!(tlb.tags[bank][other], sentinel_tags[bank][other]);
                        assert_eq!(tlb.pages[bank][other], sentinel_pages[bank][other]);
                        assert_eq!(tlb.hosts[bank][other], sentinel_hosts[bank][other]);
                    }
                }
            }
        }
    }
    assert_eq!(compared, (rounds * iterations) as u64);
    assert!(successes > 1000);
    assert!(refused_by_ram_or_code > 100);
}

#[test]
fn unusable_block_is_refused() {
    let mut tlb = TlbState::new(ENTRIES as u32, RAM_BASE, RAM_LENGTH as u32, vec![0u8; 4096], vec![0]);
    assert_eq!(tlb.refill(0x1000, 3), 0, "an access kind that does not exist");
    tlb.entries = 0;
    assert_eq!(tlb.refill(0x1000, READ), 0, "no entries");
    tlb.entries = 48;
    assert_eq!(tlb.refill(0x1000, READ), 0, "entries that are not a power of two");
    tlb.entries = 64;
    tlb.ram.clear();
    assert_eq!(tlb.refill(0x1000, READ), 0, "no ram to read tables from");
}

