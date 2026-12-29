//! Raw deflate (RFC 1951) inflater ported from `core/compression/inflate.c`.
//! No zlib dependency: one-shot `inflate_raw` and the streaming `Inflater`.

const MAX_BITS: usize = 15;
const WINDOW_SIZE: usize = 32768;

const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
    131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
    13, 13,
];
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct Huffman {
    count: [u16; 16],
    symbols: Vec<u16>,
    first_code: [u32; 16],
    base_index: [u32; 16],
}

impl Huffman {
    fn build(lengths: &[u8]) -> Result<Self, ()> {
        let mut count = [0u16; 16];
        for &length in lengths {
            if length as usize > MAX_BITS {
                return Err(());
            }
            count[length as usize] += 1;
        }
        let mut left: i32 = 1;
        for len in 1..=MAX_BITS {
            left <<= 1;
            left -= count[len] as i32;
            if left < 0 {
                return Err(());
            }
        }
        let total_codes: u32 = count[1..].iter().map(|&c| c as u32).sum();
        if left > 0 && total_codes > 1 {
            return Err(());
        }
        let mut next = [0usize; 16];
        let mut position = 0usize;
        for len in 1..=MAX_BITS {
            next[len] = position;
            position += count[len] as usize;
        }
        let mut symbols = vec![0u16; total_codes as usize];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length > 0 {
                symbols[next[length as usize]] = symbol as u16;
                next[length as usize] += 1;
            }
        }
        let mut first_code = [0u32; 16];
        let mut base_index = [0u32; 16];
        let mut first = 0u32;
        let mut index = 0u32;
        for len in 1..=MAX_BITS {
            first_code[len] = first;
            base_index[len] = index;
            let c = count[len] as u32;
            index += c;
            first = (first + c) << 1;
        }
        Ok(Self {
            count,
            symbols,
            first_code,
            base_index,
        })
    }
}

enum DecodeStep {
    Symbol(u16),
    NeedInput,
    Invalid,
}

#[allow(clippy::too_many_arguments)]
fn decode_symbol(
    table: &Huffman,
    code: &mut u32,
    length: &mut u32,
    input: &[u8],
    pos: &mut usize,
    bitbuf: &mut u64,
    bitcnt: &mut u32,
) -> DecodeStep {
    loop {
        if *bitcnt == 0 {
            if *pos >= input.len() {
                return DecodeStep::NeedInput;
            }
            *bitbuf |= u64::from(input[*pos]) << *bitcnt;
            *bitcnt += 8;
            *pos += 1;
        }
        let bit = (*bitbuf & 1) as u32;
        *bitbuf >>= 1;
        *bitcnt -= 1;
        *code = (*code << 1) | bit;
        *length += 1;
        let len = *length as usize;
        let count = table.count[len] as u32;
        if *code >= table.first_code[len] && *code - table.first_code[len] < count {
            let symbol = table.symbols[(table.base_index[len] + (*code - table.first_code[len]))
                as usize];
            *code = 0;
            *length = 0;
            return DecodeStep::Symbol(symbol);
        }
        if len >= MAX_BITS {
            *code = 0;
            *length = 0;
            return DecodeStep::Invalid;
        }
    }
}

fn fixed_litlen() -> Huffman {
    let mut lengths = [0u8; 288];
    for (symbol, length) in lengths.iter_mut().enumerate() {
        *length = match symbol {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    Huffman::build(&lengths).expect("fixed litlen table is complete")
}

fn fixed_dist() -> Huffman {
    Huffman::build(&[5u8; 32]).expect("fixed distance table is complete")
}

enum State {
    BlockHeader,
    StoredAlign,
    StoredLengths,
    Stored { remaining: usize },
    DynamicCounts,
    DynamicCodeLengths { index: usize, total: usize },
    DynamicLengths,
    DynamicRepeat { symbol: u16 },
    Codes,
    LengthExtra { symbol: u16 },
    DistanceSymbol { length: usize },
    DistanceExtra { length: usize, symbol: u16 },
    Copy { remaining: usize, distance: usize },
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// 0 in the C API: made progress or wants more input/output
    More,
    /// 1 in the C API: end of the deflate stream reached
    Done,
    /// -3 in the C API: malformed stream
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunResult {
    pub status: RunStatus,
    pub used: usize,
    pub produced: usize,
}

pub struct Inflater {
    bitbuf: u64,
    bitcnt: u32,
    state: State,
    final_block: bool,
    huff_code: u32,
    huff_len: u32,
    cl_lengths: [u8; 19],
    lengths: Vec<u8>,
    hlit: usize,
    hdist: usize,
    code_length_huff: Option<Huffman>,
    litlen: Option<Huffman>,
    dist: Option<Huffman>,
    window: Vec<u8>,
    window_pos: usize,
    window_len: usize,
}

impl Default for Inflater {
    fn default() -> Self {
        Self::new()
    }
}

impl Inflater {
    pub fn new() -> Self {
        Self {
            bitbuf: 0,
            bitcnt: 0,
            state: State::BlockHeader,
            final_block: false,
            huff_code: 0,
            huff_len: 0,
            cl_lengths: [0; 19],
            lengths: Vec::new(),
            hlit: 0,
            hdist: 0,
            code_length_huff: None,
            litlen: None,
            dist: None,
            window: vec![0u8; WINDOW_SIZE],
            window_pos: 0,
            window_len: 0,
        }
    }

    fn bits(&mut self, count: u32, input: &[u8], pos: &mut usize) -> Option<u32> {
        if count == 0 {
            return Some(0);
        }
        while self.bitcnt < count {
            if *pos >= input.len() {
                return None;
            }
            self.bitbuf |= u64::from(input[*pos]) << self.bitcnt;
            self.bitcnt += 8;
            *pos += 1;
        }
        let value = (self.bitbuf & ((1u64 << count) - 1)) as u32;
        self.bitbuf >>= count;
        self.bitcnt -= count;
        Some(value)
    }

    fn push_window(&mut self, byte: u8) {
        self.window[self.window_pos] = byte;
        self.window_pos = (self.window_pos + 1) % WINDOW_SIZE;
        if self.window_len < WINDOW_SIZE {
            self.window_len += 1;
        }
    }

    /// Feeds up to `input` and writes up to `output.len()` bytes. Returns how
    /// many bytes of this call's input were consumed and how many output bytes
    /// were produced. Unconsumed input bytes stay with the caller.
    pub fn run(&mut self, input: &[u8], output: &mut [u8]) -> RunResult {
        if output.is_empty() || input.len() > u32::MAX as usize || output.len() > u32::MAX as usize {
            return RunResult {
                status: RunStatus::Invalid,
                used: 0,
                produced: 0,
            };
        }
        let mut pos = 0usize;
        let mut produced = 0usize;
        loop {
            if matches!(self.state, State::Done) {
                return RunResult {
                    status: RunStatus::Done,
                    used: pos,
                    produced,
                };
            }
            if produced == output.len() {
                return RunResult {
                    status: RunStatus::More,
                    used: pos,
                    produced,
                };
            }
            match self.state {
                State::BlockHeader => {
                    let Some(header) = self.bits(3, input, &mut pos) else {
                        return RunResult { status: RunStatus::More, used: pos, produced };
                    };
                    self.final_block = header & 1 != 0;
                    match (header >> 1) & 3 {
                        0 => self.state = State::StoredAlign,
                        1 => {
                            self.litlen = Some(fixed_litlen());
                            self.dist = Some(fixed_dist());
                            self.state = State::Codes;
                        }
                        2 => self.state = State::DynamicCounts,
                        _ => {
                            return RunResult { status: RunStatus::Invalid, used: pos, produced };
                        }
                    }
                }
                State::StoredAlign => {
                    let drop = self.bitcnt % 8;
                    self.bitbuf >>= drop;
                    self.bitcnt -= drop;
                    self.state = State::StoredLengths;
                }
                State::StoredLengths => {
                    let Some(header) = self.bits(32, input, &mut pos) else {
                        return RunResult { status: RunStatus::More, used: pos, produced };
                    };
                    let length = (header & 0xFFFF) as u16;
                    let complement = (header >> 16) as u16;
                    if complement != !length {
                        return RunResult { status: RunStatus::Invalid, used: pos, produced };
                    }
                    self.state = State::Stored { remaining: length as usize };
                }
                State::Stored { mut remaining } => {
                    while remaining > 0 && produced < output.len() {
                        let Some(byte) = self.bits(8, input, &mut pos) else {
                            self.state = State::Stored { remaining };
                            return RunResult { status: RunStatus::More, used: pos, produced };
                        };
                        let byte = byte as u8;
                        output[produced] = byte;
                        produced += 1;
                        self.push_window(byte);
                        remaining -= 1;
                    }
                    if remaining == 0 {
                        self.state = if self.final_block {
                            State::Done
                        } else {
                            State::BlockHeader
                        };
                    } else {
                        self.state = State::Stored { remaining };
                    }
                }
                State::DynamicCounts => {
                    let Some(value) = self.bits(14, input, &mut pos) else {
                        return RunResult { status: RunStatus::More, used: pos, produced };
                    };
                    let hlit = (value & 0x1F) as usize + 257;
                    let hdist = ((value >> 5) & 0x1F) as usize + 1;
                    let hclen = ((value >> 10) & 0x0F) as usize + 4;
                    if hlit > 286 || hdist > 30 {
                        return RunResult { status: RunStatus::Invalid, used: pos, produced };
                    }
                    self.hlit = hlit;
                    self.hdist = hdist;
                    self.cl_lengths = [0; 19];
                    self.lengths.clear();
                    self.state = State::DynamicCodeLengths { index: 0, total: hclen };
                }
                State::DynamicCodeLengths { index, total } => {
                    let Some(value) = self.bits(3, input, &mut pos) else {
                        return RunResult { status: RunStatus::More, used: pos, produced };
                    };
                    self.cl_lengths[CODE_LENGTH_ORDER[index]] = value as u8;
                    let next = index + 1;
                    if next < total {
                        self.state = State::DynamicCodeLengths { index: next, total };
                    } else {
                        match Huffman::build(&self.cl_lengths) {
                            Ok(table) => {
                                self.code_length_huff = Some(table);
                                self.lengths.clear();
                                self.state = State::DynamicLengths;
                            }
                            Err(()) => {
                                return RunResult { status: RunStatus::Invalid, used: pos, produced };
                            }
                        }
                    }
                }
                State::DynamicLengths => {
                    if self.lengths.len() >= self.hlit + self.hdist {
                        let litlen = match Huffman::build(&self.lengths[..self.hlit]) {
                            Ok(table) => table,
                            Err(()) => {
                                return RunResult { status: RunStatus::Invalid, used: pos, produced };
                            }
                        };
                        let dist = match Huffman::build(&self.lengths[self.hlit..]) {
                            Ok(table) => table,
                            Err(()) => {
                                return RunResult { status: RunStatus::Invalid, used: pos, produced };
                            }
                        };
                        self.litlen = Some(litlen);
                        self.dist = Some(dist);
                        self.state = State::Codes;
                        continue;
                    }
                    let step = {
                        let table = self.code_length_huff.as_ref().expect("code length table");
                        decode_symbol(
                            table,
                            &mut self.huff_code,
                            &mut self.huff_len,
                            input,
                            &mut pos,
                            &mut self.bitbuf,
                            &mut self.bitcnt,
                        )
                    };
                    match step {
                        DecodeStep::NeedInput => {
                            return RunResult { status: RunStatus::More, used: pos, produced };
                        }
                        DecodeStep::Invalid => {
                            return RunResult { status: RunStatus::Invalid, used: pos, produced };
                        }
                        DecodeStep::Symbol(symbol) => {
                            if symbol <= 15 {
                                self.lengths.push(symbol as u8);
                            } else {
                                self.state = State::DynamicRepeat { symbol };
                            }
                        }
                    }
                }
                State::DynamicRepeat { symbol } => {
                    let (value, extra_bits, minimum) = match symbol {
                        16 => {
                            let Some(&previous) = self.lengths.last() else {
                                return RunResult { status: RunStatus::Invalid, used: pos, produced };
                            };
                            (previous, 2u32, 3usize)
                        }
                        17 => (0u8, 3u32, 3usize),
                        18 => (0u8, 7u32, 11usize),
                        _ => {
                            return RunResult { status: RunStatus::Invalid, used: pos, produced };
                        }
                    };
                    let Some(extra) = self.bits(extra_bits, input, &mut pos) else {
                        return RunResult { status: RunStatus::More, used: pos, produced };
                    };
                    let count = minimum + extra as usize;
                    if self.lengths.len() + count > self.hlit + self.hdist {
                        return RunResult { status: RunStatus::Invalid, used: pos, produced };
                    }
                    self.lengths.extend(std::iter::repeat_n(value, count));
                    self.state = State::DynamicLengths;
                }
                State::Codes => {
                    let step = {
                        let table = self.litlen.as_ref().expect("litlen table");
                        decode_symbol(
                            table,
                            &mut self.huff_code,
                            &mut self.huff_len,
                            input,
                            &mut pos,
                            &mut self.bitbuf,
                            &mut self.bitcnt,
                        )
                    };
                    match step {
                        DecodeStep::NeedInput => {
                            return RunResult { status: RunStatus::More, used: pos, produced };
                        }
                        DecodeStep::Invalid => {
                            return RunResult { status: RunStatus::Invalid, used: pos, produced };
                        }
                        DecodeStep::Symbol(symbol) => {
                            if symbol < 256 {
                                let byte = symbol as u8;
                                output[produced] = byte;
                                produced += 1;
                                self.push_window(byte);
                            } else if symbol == 256 {
                                self.state = if self.final_block {
                                    State::Done
                                } else {
                                    State::BlockHeader
                                };
                            } else if symbol <= 285 {
                                self.state = State::LengthExtra { symbol };
                            } else {
                                return RunResult { status: RunStatus::Invalid, used: pos, produced };
                            }
                        }
                    }
                }
                State::LengthExtra { symbol } => {
                    let index = (symbol - 257) as usize;
                    let Some(extra) = self.bits(LENGTH_EXTRA[index], input, &mut pos) else {
                        return RunResult { status: RunStatus::More, used: pos, produced };
                    };
                    let length = LENGTH_BASE[index] + extra as usize;
                    self.state = State::DistanceSymbol { length };
                }
                State::DistanceSymbol { length } => {
                    let step = {
                        let table = self.dist.as_ref().expect("distance table");
                        decode_symbol(
                            table,
                            &mut self.huff_code,
                            &mut self.huff_len,
                            input,
                            &mut pos,
                            &mut self.bitbuf,
                            &mut self.bitcnt,
                        )
                    };
                    match step {
                        DecodeStep::NeedInput => {
                            return RunResult { status: RunStatus::More, used: pos, produced };
                        }
                        DecodeStep::Invalid => {
                            return RunResult { status: RunStatus::Invalid, used: pos, produced };
                        }
                        DecodeStep::Symbol(symbol) => {
                            if symbol > 29 {
                                return RunResult { status: RunStatus::Invalid, used: pos, produced };
                            }
                            self.state = State::DistanceExtra { length, symbol };
                        }
                    }
                }
                State::DistanceExtra { length, symbol } => {
                    let index = symbol as usize;
                    let Some(extra) = self.bits(DIST_EXTRA[index], input, &mut pos) else {
                        return RunResult { status: RunStatus::More, used: pos, produced };
                    };
                    let distance = DIST_BASE[index] + extra as usize;
                    if distance > self.window_len {
                        return RunResult { status: RunStatus::Invalid, used: pos, produced };
                    }
                    self.state = State::Copy { remaining: length, distance };
                }
                State::Copy { mut remaining, distance } => {
                    while remaining > 0 && produced < output.len() {
                        let source = (self.window_pos + WINDOW_SIZE - distance) % WINDOW_SIZE;
                        let byte = self.window[source];
                        output[produced] = byte;
                        produced += 1;
                        self.push_window(byte);
                        remaining -= 1;
                    }
                    if remaining == 0 {
                        self.state = State::Codes;
                    } else {
                        self.state = State::Copy { remaining, distance };
                    }
                }
                State::Done => unreachable!(),
            }
        }
    }
}

/// One-shot raw deflate, mirroring `brighton_inflate_raw`: 0 on success
/// (stream ended and exactly `output.len()` bytes came out), -1 on bad
/// arguments, -3 on malformed data or a size mismatch (output is zeroed then).
pub fn inflate_raw(input: &[u8], output: &mut [u8]) -> i32 {
    if input.is_empty()
        || output.is_empty()
        || input.len() > u32::MAX as usize
        || output.len() > u32::MAX as usize
    {
        return -1;
    }
    let mut inflater = Inflater::new();
    let mut stream_pos = 0usize;
    let mut produced = 0usize;
    let mut scratch = [0u8; 1];
    loop {
        let target: &mut [u8] = if produced < output.len() {
            &mut output[produced..]
        } else {
            &mut scratch
        };
        let result = inflater.run(&input[stream_pos..], target);
        stream_pos += result.used;
        if target.len() == 1 && produced == output.len() {
            if result.produced > 0 {
                output.fill(0);
                return -3;
            }
        } else {
            produced += result.produced;
        }
        match result.status {
            RunStatus::Done => break,
            RunStatus::Invalid => {
                output.fill(0);
                return -3;
            }
            RunStatus::More => {
                if result.used == 0 && result.produced == 0 {
                    output.fill(0);
                    return -3;
                }
            }
        }
    }
    if produced != output.len() {
        output.fill(0);
        return -3;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decompress(compressed: &[u8], expected_len: usize) -> Vec<u8> {
        let mut output = vec![0u8; expected_len];
        assert_eq!(inflate_raw(compressed, &mut output), 0);
        output
    }

    fn hex_decode(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn stored_block() {
        let compressed = hex_decode("011800e7ff68656c6c6f2073746f72656420626c6f636b20776f726c64");
        assert_eq!(
            decompress(&compressed, 24),
            b"hello stored block world"
        );
    }

    #[test]
    fn fixed_huffman_block_with_match() {
        let compressed = hex_decode("cb48cdc9c957c8402701");
        assert_eq!(
            decompress(&compressed, 23),
            b"hello hello hello hello"
        );
    }

    #[test]
    fn dynamic_huffman_block() {
        let compressed = hex_decode("75955d6e84300c84afc2d5b08abaabb25da4f294d377c940fcd9092f51e4d8e3f16f6cd9e7695eb7c73c2ddbdf737dff4e5fcbfa91e9fc9e5faf79b243e9f9decfdbcfbc6d1ff566a8b33ed1b61a48571a55803737d81fc03d69c846048ed7721cd7a3c432ae0fd68e7629ed1801cba507d5cc44edd4952540e4d23c78092e7d24a1a15e6ff258b144df090e40e44e8a489c04822238544a26a77bc926e08a305990a5ddce320cb25f1d0f72161b05d00849d848a6b92f2fbc503c9d4d84128634002b3c7aa35c922565340e4235065deb12ce9e404d6103424832bd59d7dcac1aebe33d8ec48124238178c078898318dbaff101121c72c49d3b430426138470191b04254615698902582b3a796043e40e869bd64485ddd455e36c83b05b18364884f1e8524e4296520a4fb96bd9506e4530b7752d671dddb3ae1de79863160ab54475b8f1bb294459101886dad23c7b3096572ceb4a77167700580e6668b05cef8a54d22ae29794c7affbc8c25ecc3d33f8b8069bab4b7778b59eb68d56408b32a0de2603ed107fc7eef362ddcbdd8fc0b0f6bead2ded46a021fa3c4b712797b42dc6dba851a8b8ff");
        // deterministic pseudo-random word stream (Python random seed 42, 400 words)
        let output = decompress(&compressed, 2276);
        let digest = brighton_crypto::sha1(&output).unwrap();
        let digest_hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(digest_hex, "80ab5bca85cae7b33f521a7907996e5e8bb73976");
    }

    #[test]
    fn binary_bytes_and_long_distances() {
        let compressed = hex_decode("6360646266616563e7e0e4e2e6e1e5e3171014121611151397909492969195935750545256515553d7d0d4d2d6d1d5d33730343236313533b7b0b4b2b6b1b5b37770747276717573f7f0f4f2f6f1f5f30f080c0a0e090d0b8f888c8a8e898d8b4f484c4a4e494d4bcfc8cccacec9cdcb2f282c2a2e292d2bafa8acaaaea9adab6f686c6a6e696d6befe8eceaeee9edeb9f3071d2e42953a74d9f3173d6ec3973e7cd5fb070d1e2254b972d5fb172d5ea356bd7addfb071d3e62d5bb76ddfb173d7ee3d7bf7ed3f70f0d0e123478f1d3f71f2d4e93367cf9dbf70f1d2e52b57af5dbf71f3d6ed3b77efdd7ff0f0d1e3274f9f3d7ff1f2d5eb376fdfbdfff0f1d3e72f5fbf7dfff1f3d7ef3f7ffffd6718f5ffa8ff47b0ff01");
        let mut expected = Vec::new();
        for _ in 0..4 {
            expected.extend(0u8..=255);
        }
        assert_eq!(decompress(&compressed, expected.len()), expected);
    }

    #[test]
    fn streaming_one_byte_at_a_time() {
        let compressed = hex_decode("2bc94855282ccd4cce56482aca2fcf5348cbaf50c82acd2d2856c82f4b2d5228014ae72456552aa4e4a78339a36a47d58eaa1d553baa7654ed50500b00");
        let expected = b"the quick brown fox jumps over the lazy dog ".repeat(40);
        let mut inflater = Inflater::new();
        let mut output = Vec::new();
        let mut produced_total = 0usize;
        let mut input_pos = 0usize;
        let mut small = [0u8; 1];
        loop {
            assert!(input_pos < compressed.len());
            let result = inflater.run(&compressed[input_pos..input_pos + 1], &mut small);
            input_pos += result.used;
            if result.produced > 0 {
                output.push(small[0]);
                produced_total += 1;
            }
            match result.status {
                RunStatus::Done => break,
                RunStatus::Invalid => panic!("invalid at input {input_pos}"),
                RunStatus::More => {}
            }
        }
        assert_eq!(produced_total, expected.len());
        assert_eq!(output, expected);
    }

    #[test]
    fn trailing_bytes_are_not_consumed() {
        let mut compressed = hex_decode("cb48cdc9c957c8402701");
        compressed.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        let mut output = [0u8; 23];
        assert_eq!(inflate_raw(&compressed, &mut output), 0);
        assert_eq!(&output, b"hello hello hello hello");
        let mut inflater = Inflater::new();
        let mut output = [0u8; 64];
        let result = inflater.run(&compressed, &mut output);
        assert_eq!(result.status, RunStatus::Done);
        assert_eq!(result.used, 10);
        assert_eq!(result.produced, 23);
    }

    #[test]
    fn rejects_bad_data_and_zeroes_output() {
        let mut output = [0xAAu8; 16];
        assert_eq!(inflate_raw(&[0xFF, 0xFF, 0xFF], &mut output), -3);
        assert_eq!(output, [0u8; 16]);
        // bad NLEN in a stored block
        let mut bad_stored = hex_decode("011800e7ff68656c6c6f2073746f72656420626c6f636b20776f726c64");
        bad_stored[3] ^= 0xFF;
        let mut output = [0xAAu8; 24];
        assert_eq!(inflate_raw(&bad_stored, &mut output), -3);
        assert_eq!(output, [0u8; 24]);
    }

    #[test]
    fn rejects_bad_arguments() {
        let mut output = [0u8; 4];
        assert_eq!(inflate_raw(&[], &mut output), -1);
        assert_eq!(inflate_raw(&[0x03, 0x00], &mut []), -1);
    }

    #[test]
    fn exact_output_size_with_pending_end_of_block() {
        let compressed = hex_decode("cb48cdc9c957c8402701");
        let mut output = [0u8; 23];
        assert_eq!(inflate_raw(&compressed, &mut output), 0);
        assert_eq!(&output, b"hello hello hello hello");
        let mut too_small = [0u8; 22];
        assert_eq!(inflate_raw(&compressed, &mut too_small), -3);
        assert_eq!(too_small, [0u8; 22]);
    }
}
