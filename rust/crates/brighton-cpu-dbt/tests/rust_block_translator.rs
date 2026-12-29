use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use brighton_cpu_dbt::block_emitter::Relocation;
use brighton_cpu_dbt::dbt_engine::DBTEngine;
use brighton_cpu_dbt::rust_block_translator::{
    BlockCompilerBackend, CompileConfig, CompileOutput, CompileRelocation, RustBlockTranslator,
};
use brighton_cpu_dbt::translated_block::TranslationSettings;

struct MockBackend {
    calls: Arc<Mutex<Vec<String>>>,
    succeed: bool,
    record: Arc<Mutex<Option<Recorded>>>,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct Recorded {
    virtual_address: u32,
    thumb: u32,
    page_length: u32,
    dispatch: u32,
    stops: Vec<u32>,
    refills: Vec<u32>,
}

impl BlockCompilerBackend for MockBackend {
    fn compile_block(&mut self, config: &CompileConfig<'_>, output: &mut CompileOutput<'_>) -> bool {
        self.calls.lock().unwrap().push("block".to_string());
        *self.record.lock().unwrap() = Some(Recorded {
            virtual_address: config.virtual_address,
            thumb: config.thumb,
            page_length: config.page_length,
            dispatch: config.dispatch,
            stops: config.stops.to_vec(),
            refills: config.refills.to_vec(),
        });
        if !self.succeed {
            return false;
        }
        output.words[..3].copy_from_slice(&[0x1111, 0x2222, 0x3333]);
        output.word_count = 3;
        output.relocations[0] = CompileRelocation { kind: 0, index: 1, target: 5 };
        output.relocations[1] = CompileRelocation { kind: 1, index: 2, target: 7 };
        output.relocation_count = 2;
        output.links[..2].copy_from_slice(&[11, 12]);
        output.link_count = 2;
        output.successors[..3].copy_from_slice(&[100, 200, 100]);
        output.successor_count = 3;
        output.instructions = 3;
        true
    }

    fn compile_snippet_block(
        &mut self,
        config: &CompileConfig<'_>,
        output: &mut CompileOutput<'_>,
        index: u32,
        exit: u32,
    ) -> bool {
        self.calls
            .lock()
            .unwrap()
            .push(format!("snippet:{index}:{exit}"));
        self.compile_block(config, output)
    }
}

fn settings(snippets: HashMap<u32, (usize, u32)>, stops: HashSet<u32>) -> TranslationSettings {
    TranslationSettings::new(
        stops,
        snippets,
        0x10,
        0x20,
        0x30,
        0x40,
        vec![200, 260, 320],
    )
}

fn mock_translator(
    collect_successors: bool,
    succeed: bool,
) -> (RustBlockTranslator, Arc<Mutex<Vec<String>>>, Arc<Mutex<Option<Recorded>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::new(Mutex::new(None));
    let backend = MockBackend {
        calls: calls.clone(),
        succeed,
        record: record.clone(),
    };
    (
        RustBlockTranslator::with_backend(collect_successors, Some(Box::new(backend))),
        calls,
        record,
    )
}

#[test]
fn translate_converts_backend_output_and_relocations() {
    let snippets = HashMap::from([(0x1001u32, (3usize, 0x1234u32))]);
    let stops = HashSet::from([12u32, 34u32]);
    let settings = settings(snippets, stops);
    let (mut translator, calls, record) = mock_translator(true, true);
    let page = vec![0u8; 4096];
    let block = translator
        .translate(0x1000, true, &page, &settings)
        .expect("block");
    assert!(block.rust);
    assert_eq!(block.words, vec![0x1111, 0x2222, 0x3333]);
    assert_eq!(
        block.relocations,
        vec![
            Relocation::Branch { index: 1, target: 5 },
            Relocation::Slot { index: 2, local: 7 },
        ]
    );
    assert_eq!(block.link_slots, vec![11, 12]);
    assert_eq!(block.instructions, 3);
    assert_eq!(block.successors, vec![100, 200]);
    let recorded = record.lock().unwrap().clone().expect("recorded");
    assert_eq!(
        recorded,
        Recorded {
            virtual_address: 0x1000,
            thumb: 1,
            page_length: 4096,
            dispatch: 0x10,
            stops: settings.rust_stops[1].clone(),
            refills: vec![200, 260, 320],
        }
    );
    let recorded_calls = calls.lock().unwrap().clone();
    if cfg!(target_arch = "x86_64") {
        assert_eq!(recorded_calls, vec!["snippet:3:4660".to_string(), "block".to_string()]);
    } else {
        assert_eq!(recorded_calls, Vec::<String>::new());
        assert!(translator
            .translate(0x1000, true, &page, &settings)
            .is_none());
    }
}

#[test]
fn translate_can_skip_successors_and_returns_none_on_backend_failure() {
    let settings = settings(HashMap::new(), HashSet::from([8u32]));
    let page = vec![0u8; 4096];
    let (mut translator, calls, _) = mock_translator(false, true);
    let block = translator
        .translate(0x2000, false, &page, &settings)
        .expect("block");
    assert!(block.successors.is_empty());
    assert_eq!(calls.lock().unwrap().as_slice(), ["block".to_string()]);

    let (mut failing, calls, _) = mock_translator(true, false);
    assert!(failing.translate(0x2000, false, &page, &settings).is_none());
    assert_eq!(calls.lock().unwrap().as_slice(), ["block".to_string()]);
}

#[test]
fn tiny_page_and_missing_backend_are_refused() {
    let settings = settings(HashMap::new(), HashSet::from([8u32]));
    let (mut translator, _, _) = mock_translator(true, true);
    assert!(translator
        .translate(0, false, &vec![0u8; 100], &settings)
        .is_none());
    let mut empty = RustBlockTranslator::new(true);
    assert!(!empty.has_backend());
    assert!(empty
        .translate(0, false, &vec![0u8; 4096], &settings)
        .is_none());
}

#[test]
fn make_block_uses_rust_compiler_when_present_and_swift_emitters_otherwise() {
    let settings = settings(HashMap::new(), HashSet::new());
    let page = vec![0u8; 4096];
    let (mut translator, _, _) = mock_translator(false, true);
    let block = DBTEngine::make_block(0, false, &page, &settings, Some(&mut translator), None).unwrap();
    assert!(block.rust);
    assert_eq!(block.words[0], 0x1111);

    let mut no_output = vec![0u8; 4096];
    no_output[0..4].copy_from_slice(&0xE3A0_0001u32.to_le_bytes()); // mov r0, #1
    no_output[4..8].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes()); // b self
    let block = DBTEngine::make_block(0, false, &no_output, &settings, None, None).unwrap();
    assert!(!block.rust);
    assert!(block.instructions >= 1);
    assert!(!block.words.is_empty());
}

