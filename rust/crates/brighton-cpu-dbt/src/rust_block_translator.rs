//! `RustBlockTranslator`, ported from
//! `engine/cpu/dbt/RustBlockTranslator.swift`.
//!
//! The Swift implementation bridges to the C ABI in `core/rust`
//! (`brighton_compile_block` / `brighton_x64_compile_block`). This crate is
//! pure Rust and has no dependency on that library, so the bridge is a
//! trait boundary: a backend receives the C-shaped compile config and writes
//! into the scratch output buffers, and this module converts the result to
//! a `TranslatedBlock` exactly as the Swift wrapper does.

use std::collections::HashSet;

use crate::block_emitter::Relocation;
use crate::translated_block::{TranslatedBlock, TranslationSettings};

pub const WORD_CAPACITY: usize = 8192;
pub const RELOCATION_CAPACITY: usize = 256;
pub const SLOT_CAPACITY: usize = 32;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompileRelocation {
    pub kind: u32,
    pub index: u32,
    pub target: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct CompileConfig<'a> {
    pub page: &'a [u8],
    pub page_length: u32,
    pub virtual_address: u32,
    pub thumb: u32,
    pub dispatch: u32,
    pub dispatch_link: u32,
    pub exit: u32,
    pub interpret: u32,
    /// sorted ascending
    pub stops: &'a [u32],
    pub refills: &'a [u32],
}

pub struct CompileOutput<'a> {
    pub words: &'a mut [u32],
    pub word_capacity: u32,
    pub relocations: &'a mut [CompileRelocation],
    pub relocation_capacity: u32,
    pub links: &'a mut [u32],
    pub link_capacity: u32,
    pub successors: &'a mut [u32],
    pub successor_capacity: u32,
    pub word_count: u32,
    pub relocation_count: u32,
    pub link_count: u32,
    pub successor_count: u32,
    pub instructions: u32,
}

impl<'a> CompileOutput<'a> {
    pub fn new(
        words: &'a mut [u32],
        relocations: &'a mut [CompileRelocation],
        links: &'a mut [u32],
        successors: &'a mut [u32],
    ) -> Self {
        Self {
            word_capacity: words.len() as u32,
            words,
            relocation_capacity: relocations.len() as u32,
            relocations,
            link_capacity: links.len() as u32,
            links,
            successor_capacity: successors.len() as u32,
            successors,
            word_count: 0,
            relocation_count: 0,
            link_count: 0,
            successor_count: 0,
            instructions: 0,
        }
    }
}

/// Host/backend boundary for the Rust block compiler.
pub trait BlockCompilerBackend: Send {
    /// returns true with a whole relocatable block in `output`
    fn compile_block(&mut self, config: &CompileConfig<'_>, output: &mut CompileOutput<'_>) -> bool;

    /// x86-64 hosts start a snippet's block with a call standing for the
    /// guest code up to `exit`
    fn compile_snippet_block(
        &mut self,
        config: &CompileConfig<'_>,
        output: &mut CompileOutput<'_>,
        index: u32,
        exit: u32,
    ) -> bool {
        let _ = (index, exit);
        self.compile_block(config, output)
    }

    /// x86-64 hosts only run blocks compiled by the Rust compiler; a refusal
    /// must not fall back to the AArch64 emitters.
    fn requires_rust_blocks(&self) -> bool {
        false
    }
}

pub struct RustBlockTranslator {
    words: Vec<u32>,
    relocations: Vec<CompileRelocation>,
    links: Vec<u32>,
    successors: Vec<u32>,
    collect_successors: bool,
    backend: Option<Box<dyn BlockCompilerBackend>>,
}

impl RustBlockTranslator {
    pub fn new(collect_successors: bool) -> Self {
        Self::with_backend(collect_successors, None)
    }

    pub fn with_backend(
        collect_successors: bool,
        backend: Option<Box<dyn BlockCompilerBackend>>,
    ) -> Self {
        Self {
            words: vec![0; WORD_CAPACITY],
            relocations: vec![CompileRelocation::default(); RELOCATION_CAPACITY],
            links: vec![0; SLOT_CAPACITY],
            successors: vec![0; SLOT_CAPACITY],
            collect_successors,
            backend,
        }
    }

    pub fn has_backend(&self) -> bool {
        self.backend.is_some()
    }

    pub fn requires_rust_blocks(&self) -> bool {
        self.backend
            .as_ref()
            .map_or(false, |backend| backend.requires_rust_blocks())
    }

    pub fn translate(
        &mut self,
        virtual_address: u32,
        thumb: bool,
        page: &[u8],
        settings: &TranslationSettings,
    ) -> Option<TranslatedBlock> {
        if page.len() < 4096 {
            return None;
        }
        let snippet = settings.snippets.get(&(virtual_address | u32::from(thumb)));
        if !cfg!(target_arch = "x86_64") && snippet.is_some() {
            return None;
        }
        let stops = &settings.rust_stops[usize::from(thumb)];
        let refills = &settings.rust_refills;
        let config = CompileConfig {
            page,
            page_length: 4096,
            virtual_address,
            thumb: u32::from(thumb),
            dispatch: settings.dispatch_word as u32,
            dispatch_link: settings.dispatch_link_word as u32,
            exit: settings.exit_word as u32,
            interpret: settings.interpret_word as u32,
            stops,
            refills,
        };
        let mut backend = self.backend.take()?;
        let mut output = CompileOutput::new(
            &mut self.words,
            &mut self.relocations,
            &mut self.links,
            &mut self.successors,
        );
        let compiled = if cfg!(target_arch = "x86_64") {
            if let Some(&(index, exit)) = snippet {
                backend.compile_snippet_block(&config, &mut output, index as u32, exit)
            } else {
                backend.compile_block(&config, &mut output)
            }
        } else {
            backend.compile_block(&config, &mut output)
        };
        let word_count = output.word_count as usize;
        let relocation_count = output.relocation_count as usize;
        let link_count = output.link_count as usize;
        let successor_count = output.successor_count as usize;
        let instructions = output.instructions as usize;
        drop(output);
        if !compiled
            || word_count > self.words.len()
            || relocation_count > self.relocations.len()
            || link_count > self.links.len()
            || successor_count > self.successors.len()
        {
            self.backend = Some(backend);
            return None;
        }
        let placements: Vec<Relocation> = self.relocations
            [..relocation_count]
            .iter()
            .map(|relocation| {
                if relocation.kind == 0 {
                    Relocation::Branch {
                        index: relocation.index as usize,
                        target: relocation.target as usize,
                    }
                } else {
                    Relocation::Slot {
                        index: relocation.index as usize,
                        local: relocation.target as usize,
                    }
                }
            })
            .collect();
        let words = self.words[..word_count.min(self.words.len())].to_vec();
        let link_slots: Vec<usize> = self.links[..link_count.min(self.links.len())]
            .iter()
            .map(|&value| value as usize)
            .collect();
        let successors: Vec<u32> = if self.collect_successors {
            let mut set: HashSet<u32> = HashSet::new();
            for &value in &self.successors[..successor_count.min(self.successors.len())] {
                set.insert(value);
            }
            let mut values: Vec<u32> = set.into_iter().collect();
            values.sort_unstable();
            values
        } else {
            Vec::new()
        };
        self.backend = Some(backend);
        let mut block = TranslatedBlock {
            rust: true,
            native_x64: cfg!(target_arch = "x86_64"),
            words,
            relocations: placements,
            link_slots,
            instructions,
            successors,
        };
        block.rust = true;
        Some(block)
    }
}

impl Default for RustBlockTranslator {
    fn default() -> Self {
        Self::new(true)
    }
}
