//! `TranslationSettings` and `TranslatedBlock`, ported from
//! `engine/cpu/dbt/TranslatedBlock.swift`.

use std::collections::{HashMap, HashSet};

use crate::block_emitter::Relocation;

#[derive(Clone, Debug)]
pub struct TranslationSettings {
    pub stop_addresses: HashSet<u32>,
    pub snippets: HashMap<u32, (usize, u32)>,
    pub dispatch_word: usize,
    pub dispatch_link_word: usize,
    pub exit_word: usize,
    pub interpret_word: usize,
    pub refill_thunks: Vec<usize>,
    /// stop addresses sorted for the Rust compiler's binary search, ARM at 0, Thumb at 1
    pub rust_stops: [Vec<u32>; 2],
    pub rust_refills: Vec<u32>,
}

impl TranslationSettings {
    pub fn new(
        stop_addresses: HashSet<u32>,
        snippets: HashMap<u32, (usize, u32)>,
        dispatch_word: usize,
        dispatch_link_word: usize,
        exit_word: usize,
        interpret_word: usize,
        refill_thunks: Vec<usize>,
    ) -> Self {
        let mut arm_stops: HashSet<u32> = stop_addresses.clone();
        let mut thumb_stops: HashSet<u32> = stop_addresses.clone();
        for key in snippets.keys() {
            if key & 1 != 0 {
                thumb_stops.insert(key & !1);
            } else {
                arm_stops.insert(key & !1);
            }
        }
        let mut rust_stops = [arm_stops, thumb_stops].map(|set| {
            let mut values: Vec<u32> = set.into_iter().collect();
            values.sort_unstable();
            values
        });
        // keep the array mutable for potential future sorting tweaks
        rust_stops[0].sort_unstable();
        rust_stops[1].sort_unstable();
        let rust_refills = refill_thunks.iter().map(|&value| value as u32).collect();
        Self {
            stop_addresses,
            snippets,
            dispatch_word,
            dispatch_link_word,
            exit_word,
            interpret_word,
            refill_thunks,
            rust_stops,
            rust_refills,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslatedBlock {
    pub rust: bool,
    pub words: Vec<u32>,
    pub relocations: Vec<Relocation>,
    pub link_slots: Vec<usize>,
    pub instructions: usize,
    /// addresses on the block's page, in its instruction set, that it goes on to
    pub successors: Vec<u32>,
}

impl TranslatedBlock {
    /// the words of the block started at region word `start`
    pub fn placed(&self, start: usize) -> Vec<u32> {
        let mut words = vec![0u32; self.words.len()];
        self.place(start, &mut words);
        words
    }

    pub fn place(&self, start: usize, placed: &mut [u32]) {
        assert!(placed.len() >= self.words.len());
        placed[..self.words.len()].copy_from_slice(&self.words);
        for relocation in &self.relocations {
            match *relocation {
                Relocation::Branch { index, target } => {
                    let delta = target as i64 - (start as i64 + index as i64);
                    assert!(
                        delta >= -(1i64 << 25) && delta < (1i64 << 25),
                        "branch out of range"
                    );
                    placed[index] |= (delta as u32) & 0x03FF_FFFF;
                }
                Relocation::Slot { index, local } => {
                    let slot = (start + local) as u32;
                    placed[index] |= (slot & 0xFFFF) << 5;
                    placed[index + 1] |= (slot >> 16) << 5;
                }
            }
        }
    }
}
