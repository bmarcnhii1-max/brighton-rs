//! CP15 helpers, ported from `engine/cpu/armv7/CP15State.swift`.

pub fn is_cache_maintenance(coprocessor: usize, opc1: usize, crn: usize, crm: usize) -> bool {
    coprocessor == 15
        && opc1 == 0
        && crn == 7
        && matches!(crm, 1 | 5 | 6 | 10 | 11 | 13 | 14)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CP15State {
    pub sctlr: u32,
    pub ttbr0: u32,
    pub ttbr1: u32,
    pub ttbcr: u32,
    pub dacr: u32,
    pub context_id: u32,
    pub user_ttbr0: u32,
    pub user_ttbcr: u32,
    pub thread_ids: (u32, u32, u32),
    pub faults: (u32, u32, u32, u32),
    storage: std::collections::HashMap<(usize, usize, usize, usize, usize), u32>,
}

impl CP15State {
    pub fn take_translated(
        &mut self,
        ttbr0: u32,
        ttbcr: u32,
        context_id: u32,
        user_ttbr0: u32,
        user_ttbcr: u32,
        thread_ids: (u32, u32, u32),
    ) {
        self.ttbr0 = ttbr0;
        self.ttbcr = ttbcr;
        self.context_id = context_id;
        self.user_ttbr0 = user_ttbr0;
        self.user_ttbcr = user_ttbcr;
        self.thread_ids = thread_ids;
    }

    fn remember_user_space(&mut self) {
        if self.ttbr0 != self.ttbr1 {
            self.user_ttbr0 = self.ttbr0;
            self.user_ttbcr = self.ttbcr;
        }
    }

    pub fn write(
        &mut self,
        coprocessor: usize,
        opc1: usize,
        crn: usize,
        crm: usize,
        opc2: usize,
        value: u32,
    ) {
        if is_cache_maintenance(coprocessor, opc1, crn, crm) {
            return;
        }
        if coprocessor == 15 && opc1 == 0 && crm == 0 {
            match (crn, opc2) {
                (1, 0) => {
                    self.sctlr = value;
                    return;
                }
                (2, 0) => {
                    self.ttbr0 = value;
                    self.remember_user_space();
                    return;
                }
                (2, 1) => {
                    self.ttbr1 = value;
                    return;
                }
                (2, 2) => {
                    self.ttbcr = value;
                    self.remember_user_space();
                    return;
                }
                (3, 0) => {
                    self.dacr = value;
                    return;
                }
                (5, 0) => self.faults.0 = value,
                (5, 1) => self.faults.1 = value,
                (6, 0) => self.faults.2 = value,
                (6, 2) => self.faults.3 = value,
                _ => {}
            }
        }
        if coprocessor == 15 && opc1 == 0 && crn == 13 && crm == 0 {
            match opc2 {
                1 => {
                    self.context_id = value;
                    return;
                }
                2 => {
                    self.thread_ids.0 = value;
                    return;
                }
                3 => {
                    self.thread_ids.1 = value;
                    return;
                }
                4 => {
                    self.thread_ids.2 = value;
                    return;
                }
                _ => {}
            }
        }
        self.storage.insert((coprocessor, opc1, crn, crm, opc2), value);
    }

    pub fn read(&self, coprocessor: usize, opc1: usize, crn: usize, crm: usize, opc2: usize) -> u32 {
        if coprocessor == 15 && opc1 == 0 && crm == 0 {
            match (crn, opc2) {
                (1, 0) => return self.sctlr,
                (2, 0) => return self.ttbr0,
                (2, 1) => return self.ttbr1,
                (2, 2) => return self.ttbcr,
                (3, 0) => return self.dacr,
                _ => {}
            }
        }
        if coprocessor == 15 && opc1 == 0 && crn == 13 && crm == 0 {
            match opc2 {
                1 => return self.context_id,
                2 => return self.thread_ids.0,
                3 => return self.thread_ids.1,
                4 => return self.thread_ids.2,
                _ => {}
            }
        }
        *self
            .storage
            .get(&(coprocessor, opc1, crn, crm, opc2))
            .unwrap_or(&0)
    }
}
