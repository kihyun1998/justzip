use std::marker::PhantomData;
use std::sync::OnceLock;

use crate::Error;
use crate::stream::ByteStream;

const MAX_CODE_BITS: usize = 15;
const END_OF_BLOCK: usize = 256;

const LITLEN_ROOT_BITS: u32 = 11;
const DISTANCE_ROOT_BITS: u32 = 8;
const CODE_LENGTH_ROOT_BITS: u32 = 7;

const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

const LENGTHS: [(u16, u8); 29] = [
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 1),
    (13, 1),
    (15, 1),
    (17, 1),
    (19, 2),
    (23, 2),
    (27, 2),
    (31, 2),
    (35, 3),
    (43, 3),
    (51, 3),
    (59, 3),
    (67, 4),
    (83, 4),
    (99, 4),
    (115, 4),
    (131, 5),
    (163, 5),
    (195, 5),
    (227, 5),
    (258, 0),
];

const DISTANCES: [(u16, u8); 32] = [
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 1),
    (7, 1),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 4),
    (49, 4),
    (65, 5),
    (97, 5),
    (129, 6),
    (193, 6),
    (257, 7),
    (385, 7),
    (513, 8),
    (769, 8),
    (1025, 9),
    (1537, 9),
    (2049, 10),
    (3073, 10),
    (4097, 11),
    (6145, 11),
    (8193, 12),
    (12289, 12),
    (16385, 13),
    (24577, 13),
    (32769, 14),
    (49153, 14),
];

const SURE_BITS: u32 = 56;

pub(crate) trait Format {
    const WINDOW: usize;
    const BUFFER: usize;
    const MAX_MATCH: usize;
    const MATCH_BITS: u32;
    const LENGTHS: [(u16, u8); 29];
    const DISTANCES: &'static [(u16, u8)];

    fn fixed_tables() -> &'static Tables;
}

/// RFC 1951.
pub(crate) struct Deflate;

impl Format for Deflate {
    const WINDOW: usize = 32 * 1024;
    const BUFFER: usize = 128 * 1024;
    const MAX_MATCH: usize = 258;
    const MATCH_BITS: u32 = 15 + 5 + 15 + 13;
    const LENGTHS: [(u16, u8); 29] = LENGTHS;
    const DISTANCES: &'static [(u16, u8)] = DISTANCES.split_at(30).0;

    fn fixed_tables() -> &'static Tables {
        static FIXED: OnceLock<Tables> = OnceLock::new();
        FIXED.get_or_init(Tables::fixed::<Self>)
    }
}

/// APPNOTE, section 4.4.5, method 9.
pub(crate) struct Deflate64;

impl Format for Deflate64 {
    const WINDOW: usize = 64 * 1024;
    const BUFFER: usize = 256 * 1024;
    const MAX_MATCH: usize = 3 + 0xffff;
    const MATCH_BITS: u32 = 15 + 16 + 15 + 14;
    const LENGTHS: [(u16, u8); 29] = {
        let mut lengths = LENGTHS;
        lengths[28] = (3, 16);
        lengths
    };
    const DISTANCES: &'static [(u16, u8)] = &DISTANCES;

    fn fixed_tables() -> &'static Tables {
        static FIXED: OnceLock<Tables> = OnceLock::new();
        FIXED.get_or_init(Tables::fixed::<Self>)
    }
}

#[derive(Clone, Copy)]
struct Entry(u32);

impl Entry {
    const LITERAL: u32 = 1 << 15;
    const END: u32 = 1 << 14;
    const SUBTABLE: u32 = 1 << 13;
    const INVALID: u32 = 1 << 7;

    fn based((base, extra): (u16, u8)) -> Self {
        Self(u32::from(base) << 16 | u32::from(extra) << 8)
    }

    fn litlen<F: Format>(symbol: usize) -> Self {
        match symbol {
            0..END_OF_BLOCK => Self((symbol as u32) << 16 | Self::LITERAL),
            END_OF_BLOCK => Self(Self::END),
            _ => F::LENGTHS
                .get(symbol - 257)
                .map_or(Self(Self::INVALID), |&row| Self::based(row)),
        }
    }

    fn distance<F: Format>(symbol: usize) -> Self {
        F::DISTANCES
            .get(symbol)
            .map_or(Self(Self::INVALID), |&row| Self::based(row))
    }

    fn code_length(symbol: usize) -> Self {
        Self((symbol as u32) << 16)
    }

    fn is(self, flag: u32) -> bool {
        self.0 & flag != 0
    }

    fn code_bits(self) -> u32 {
        self.0 & 0x7f
    }

    fn extra_bits(self) -> u32 {
        (self.0 >> 8) & 0x1f
    }

    fn value(self) -> usize {
        (self.0 >> 16) as usize
    }

    fn with_code_bits(self, bits: usize) -> Self {
        Self(self.0 | bits as u32)
    }
}

#[derive(Default)]
struct Table {
    entries: Vec<Entry>,
    root_bits: u32,
}

impl Table {
    /// Builds the table of the canonical code with these lengths (RFC 1951,
    /// section 3.2.2). `allow_single` accepts a code of no symbols, or of one
    /// symbol one bit long, which leaves bit patterns that mean nothing.
    fn build(
        &mut self,
        lengths: &[u8],
        root_bits: u32,
        allow_single: bool,
        entry: fn(usize) -> Entry,
    ) -> Result<(), Error> {
        let mut counts = [0u32; MAX_CODE_BITS + 1];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        counts[0] = 0;

        let mut next_code = [0u32; MAX_CODE_BITS + 2];
        for bits in 1..=MAX_CODE_BITS {
            let end = next_code[bits] + counts[bits];
            if end > 1 << bits {
                return Err(Error::damaged(
                    "a DEFLATE block has an over-subscribed code",
                ));
            }
            next_code[bits + 1] = end << 1;
        }
        let complete = next_code[MAX_CODE_BITS + 1] == 1 << (MAX_CODE_BITS + 1);
        let single = counts[2..].iter().all(|&count| count == 0);
        if !(complete || allow_single && single) {
            return Err(Error::damaged("a DEFLATE block has an incomplete code"));
        }

        let root_size = 1usize << root_bits;
        self.root_bits = root_bits;
        self.entries.clear();
        self.entries.resize(root_size, Entry(Entry::INVALID | 1));

        let mut codes = [(0usize, 0usize); 320];
        for (code, &length) in codes.iter_mut().zip(lengths) {
            let length = usize::from(length);
            if length > 0 {
                let value = next_code[length] as u16;
                next_code[length] += 1;
                *code = (usize::from(value.reverse_bits() >> (16 - length)), length);
            }
        }
        let codes = &codes[..lengths.len()];

        let root = root_bits as usize;
        let mut longest = [0u8; 1 << LITLEN_ROOT_BITS];
        for &(reversed, length) in codes.iter().filter(|(_, length)| *length > root) {
            let slot = &mut longest[reversed & (root_size - 1)];
            *slot = (*slot).max(length as u8);
        }
        for (prefix, &length) in longest[..root_size].iter().enumerate() {
            if length > 0 {
                let bits = u32::from(length) - root_bits;
                let start = self.entries.len() as u32;
                self.entries[prefix] = Entry(start << 16 | bits << 8 | Entry::SUBTABLE);
                self.entries
                    .resize(self.entries.len() + (1 << bits), Entry(Entry::INVALID | 1));
            }
        }

        for (symbol, &(reversed, length)) in codes.iter().enumerate() {
            if length == 0 {
                continue;
            }
            let entry = entry(symbol).with_code_bits(length);
            let (slots, first, step) = if length <= root {
                (&mut self.entries[..root_size], reversed, 1 << length)
            } else {
                let subtable = self.entries[reversed & (root_size - 1)];
                let start = subtable.value();
                let size = 1usize << subtable.extra_bits();
                let slots = &mut self.entries[start..start + size];
                (slots, reversed >> root, 1 << (length - root))
            };
            for slot in slots[first..].iter_mut().step_by(step) {
                *slot = entry;
            }
        }
        Ok(())
    }

    #[inline(always)]
    fn lookup(&self, bits: u64) -> Entry {
        let entry = self.entries[bits as usize & ((1 << self.root_bits) - 1)];
        if !entry.is(Entry::SUBTABLE) {
            return entry;
        }
        let index = (bits >> self.root_bits) as usize & ((1 << entry.extra_bits()) - 1);
        self.entries[entry.value() + index]
    }
}

#[derive(Default)]
pub(crate) struct Tables {
    litlen: Table,
    distance: Table,
}

impl Tables {
    fn build<F: Format>(&mut self, litlen: &[u8], distance: &[u8]) -> Result<(), Error> {
        self.litlen
            .build(litlen, LITLEN_ROOT_BITS, true, Entry::litlen::<F>)?;
        self.distance
            .build(distance, DISTANCE_ROOT_BITS, true, Entry::distance::<F>)
    }

    fn fixed<F: Format>() -> Self {
        let mut litlen = [8; 288];
        litlen[144..256].fill(9);
        litlen[256..280].fill(7);
        let mut tables = Self::default();
        tables
            .build::<F>(&litlen, &[5; 32])
            .expect("the fixed codes are complete");
        tables
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    NeedInput,
    OutputFull,
    Done,
}

#[derive(Clone, Copy)]
enum State {
    BlockHeader,
    StoredHeader,
    Stored { left: usize },
    DynamicHeader,
    CodeLengthCode { counts: CodeCounts, read: usize },
    CodeLengths { counts: CodeCounts, read: usize },
    FixedBlock,
    DynamicBlock,
    Done,
}

#[derive(Clone, Copy)]
struct CodeCounts {
    litlen: usize,
    distance: usize,
    code_length: usize,
}

pub(crate) struct Inflate<F = Deflate> {
    bits: u64,
    bit_count: u32,
    state: State,
    last_block: bool,
    lengths: [u8; 320],
    code_lengths: Table,
    tables: Tables,
    pending_length: usize,
    buffer: Box<[u8]>,
    filled: usize,
    consumed: usize,
    format: PhantomData<F>,
}

impl<F: Format> Inflate<F> {
    pub(crate) fn new() -> Self {
        Self {
            bits: 0,
            bit_count: 0,
            state: State::BlockHeader,
            last_block: false,
            lengths: [0; 320],
            code_lengths: Table::default(),
            tables: Tables::default(),
            pending_length: 0,
            buffer: vec![0; F::BUFFER].into_boxed_slice(),
            filled: 0,
            consumed: 0,
            format: PhantomData,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.bits = 0;
        self.bit_count = 0;
        self.state = State::BlockHeader;
        self.last_block = false;
        self.pending_length = 0;
        self.filled = 0;
        self.consumed = 0;
    }

    pub(crate) fn output(&self) -> &[u8] {
        &self.buffer[self.consumed..self.filled]
    }

    pub(crate) fn consume(&mut self, count: usize) {
        self.consumed += count;
        debug_assert!(self.consumed <= self.filled);
    }

    pub(crate) fn unused_bytes(&self) -> usize {
        self.bit_count as usize / 8
    }

    pub(crate) fn step(&mut self, input: &[u8]) -> Result<(usize, Status), Error> {
        let mut rest = input;
        let status = self.run(&mut rest)?;
        Ok((input.len() - rest.len(), status))
    }

    pub(crate) fn read_from(&mut self, source: &mut impl ByteStream) -> Result<bool, Error> {
        loop {
            let input = source.fill()?;
            let at_end = input.is_empty();
            let (used, status) = self.step(input)?;
            source.consume(used);
            match status {
                Status::Done => return Ok(true),
                Status::NeedInput if at_end => {
                    return Err(Error::damaged("the compressed data is cut short"));
                }
                _ if !self.output().is_empty() => return Ok(false),
                Status::NeedInput | Status::OutputFull => {}
            }
        }
    }

    fn run(&mut self, input: &mut &[u8]) -> Result<Status, Error> {
        loop {
            match self.state {
                State::BlockHeader => {
                    let Some(header) = self.take_bits(3, input) else {
                        return Ok(Status::NeedInput);
                    };
                    self.last_block = header & 1 == 1;
                    self.state = match header >> 1 {
                        0 => State::StoredHeader,
                        1 => State::FixedBlock,
                        2 => State::DynamicHeader,
                        _ => return Err(Error::damaged("a DEFLATE block has an unknown type")),
                    };
                }
                State::StoredHeader => {
                    let padding = self.bit_count % 8;
                    self.drop_bits(padding);
                    let Some(lengths) = self.take_bits(32, input) else {
                        return Ok(Status::NeedInput);
                    };
                    let left = lengths & 0xffff;
                    if left ^ (lengths >> 16) != 0xffff {
                        return Err(Error::damaged("a stored DEFLATE block has a wrong length"));
                    }
                    self.state = State::Stored {
                        left: left as usize,
                    };
                }
                State::Stored { left: 0 } => self.end_block(),
                State::Stored { left } => {
                    if !self.make_room() {
                        return Ok(Status::OutputFull);
                    }
                    let room = &mut self.buffer[self.filled..];
                    let copied = if self.bit_count > 0 {
                        room[0] = self.bits as u8;
                        self.drop_bits(8);
                        1
                    } else {
                        let count = left.min(room.len()).min(input.len());
                        let (now, later) = input.split_at(count);
                        room[..count].copy_from_slice(now);
                        *input = later;
                        count
                    };
                    if copied == 0 {
                        return Ok(Status::NeedInput);
                    }
                    self.filled += copied;
                    self.state = State::Stored {
                        left: left - copied,
                    };
                }
                State::DynamicHeader => {
                    let Some(header) = self.take_bits(14, input) else {
                        return Ok(Status::NeedInput);
                    };
                    let counts = CodeCounts {
                        litlen: (header & 0x1f) as usize + 257,
                        distance: (header >> 5 & 0x1f) as usize + 1,
                        code_length: (header >> 10) as usize + 4,
                    };
                    if counts.litlen > 286 {
                        return Err(Error::damaged("a DEFLATE block has too many length codes"));
                    }
                    self.lengths = [0; 320];
                    self.state = State::CodeLengthCode { counts, read: 0 };
                }
                State::CodeLengthCode { counts, read } if read == counts.code_length => {
                    self.code_lengths.build(
                        &self.lengths[..19],
                        CODE_LENGTH_ROOT_BITS,
                        false,
                        Entry::code_length,
                    )?;
                    self.state = State::CodeLengths { counts, read: 0 };
                }
                State::CodeLengthCode { counts, read } => {
                    let Some(length) = self.take_bits(3, input) else {
                        return Ok(Status::NeedInput);
                    };
                    self.lengths[CODE_LENGTH_ORDER[read]] = length as u8;
                    self.state = State::CodeLengthCode {
                        counts,
                        read: read + 1,
                    };
                }
                State::CodeLengths { counts, read } => {
                    let total = counts.litlen + counts.distance;
                    if read == total {
                        if self.lengths[END_OF_BLOCK] == 0 {
                            return Err(Error::damaged("a DEFLATE block has no end code"));
                        }
                        let (litlen, distance) = self.lengths[..total].split_at(counts.litlen);
                        self.tables.build::<F>(litlen, distance)?;
                        self.state = State::DynamicBlock;
                        continue;
                    }
                    let Some(count) = self.read_code_length(read, total, input)? else {
                        return Ok(Status::NeedInput);
                    };
                    self.state = State::CodeLengths {
                        counts,
                        read: read + count,
                    };
                }
                State::FixedBlock | State::DynamicBlock => {
                    if !self.make_room() {
                        return Ok(Status::OutputFull);
                    }
                    match self.decode_symbols(input)? {
                        Symbols::NeedInput => return Ok(Status::NeedInput),
                        Symbols::NeedRoom => {}
                        Symbols::End => self.end_block(),
                    }
                }
                State::Done => return Ok(Status::Done),
            }
        }
    }

    fn end_block(&mut self) {
        self.state = if self.last_block {
            State::Done
        } else {
            State::BlockHeader
        };
    }

    fn make_room(&mut self) -> bool {
        if self.buffer.len() - self.filled >= F::MAX_MATCH {
            return true;
        }
        if self.consumed < self.filled {
            return false;
        }
        self.buffer
            .copy_within(self.filled - F::WINDOW..self.filled, 0);
        self.filled = F::WINDOW;
        self.consumed = F::WINDOW;
        true
    }

    fn fill_bits(&mut self, input: &mut &[u8]) {
        while self.bit_count <= 56 {
            let Some((&byte, rest)) = input.split_first() else {
                return;
            };
            self.bits |= u64::from(byte) << self.bit_count;
            self.bit_count += 8;
            *input = rest;
        }
    }

    fn drop_bits(&mut self, count: u32) {
        self.bits >>= count;
        self.bit_count -= count;
    }

    fn take_bits(&mut self, count: u32, input: &mut &[u8]) -> Option<u32> {
        if self.bit_count < count {
            self.fill_bits(input);
        }
        if self.bit_count < count {
            return None;
        }
        let value = self.bits & ((1 << count) - 1);
        self.drop_bits(count);
        Some(value as u32)
    }

    fn read_code_length(
        &mut self,
        read: usize,
        total: usize,
        input: &mut &[u8],
    ) -> Result<Option<usize>, Error> {
        self.fill_bits(input);
        let entry = self.code_lengths.lookup(self.bits);
        let symbol = entry.value();
        let (length, base, extra) = match symbol {
            16 if read == 0 => {
                return Err(Error::damaged(
                    "a DEFLATE block repeats a length before the first",
                ));
            }
            16 => (self.lengths[read - 1], 3, 2),
            17 => (0, 3, 3),
            18 => (0, 11, 7),
            _ => (symbol as u8, 1, 0),
        };
        if self.bit_count < entry.code_bits() + extra {
            return Ok(None);
        }
        self.drop_bits(entry.code_bits());
        let count = base + (self.bits & ((1 << extra) - 1)) as usize;
        self.drop_bits(extra);
        if count > total - read {
            return Err(Error::damaged("a DEFLATE block repeats a length too often"));
        }
        self.lengths[read..read + count].fill(length);
        Ok(Some(count))
    }

    fn decode_symbols(&mut self, input: &mut &[u8]) -> Result<Symbols, Error> {
        let tables = match self.state {
            State::FixedBlock => F::fixed_tables(),
            _ => &self.tables,
        };
        let buffer = &mut *self.buffer;
        let mut bits = self.bits;
        let mut bit_count = self.bit_count;
        let mut filled = self.filled;
        let mut pending_length = self.pending_length;
        let mut rest = *input;

        let outcome = loop {
            if filled > F::BUFFER - F::MAX_MATCH {
                break Ok(Symbols::NeedRoom);
            }
            if let Some(word) = rest.first_chunk::<8>() {
                bits |= u64::from_le_bytes(*word) << bit_count;
                rest = &rest[(63 - bit_count as usize) / 8..];
                bit_count |= SURE_BITS;
            } else {
                bits &= (1 << bit_count) - 1;
                while bit_count < SURE_BITS {
                    let Some((&byte, after)) = rest.split_first() else {
                        break;
                    };
                    bits |= u64::from(byte) << bit_count;
                    bit_count += 8;
                    rest = after;
                }
            }

            let mut length = pending_length;
            let mut used = 0;
            if F::MATCH_BITS <= SURE_BITS || length == 0 {
                let entry = tables.litlen.lookup(bits);
                if entry.code_bits() > bit_count {
                    break Ok(Symbols::NeedInput);
                }
                if entry.is(Entry::LITERAL) {
                    buffer[filled] = entry.value() as u8;
                    filled += 1;
                    bits >>= entry.code_bits();
                    bit_count -= entry.code_bits();
                    continue;
                }
                if entry.is(Entry::END) {
                    bits >>= entry.code_bits();
                    bit_count -= entry.code_bits();
                    break Ok(Symbols::End);
                }
                if entry.is(Entry::INVALID) {
                    break Err(Error::damaged("a DEFLATE block has an unknown length code"));
                }

                used = entry.code_bits();
                length = entry.value() + extra(bits >> used, entry.extra_bits());
                used += entry.extra_bits();
                if F::MATCH_BITS > SURE_BITS {
                    if used > bit_count {
                        break Ok(Symbols::NeedInput);
                    }
                    bits >>= used;
                    bit_count -= used;
                    pending_length = length;
                    continue;
                }
            }
            let entry = tables.distance.lookup(bits >> used);
            used += entry.code_bits();
            if used > bit_count {
                break Ok(Symbols::NeedInput);
            }
            if entry.is(Entry::INVALID) {
                break Err(Error::damaged(
                    "a DEFLATE block has an unknown distance code",
                ));
            }
            let distance = entry.value() + extra(bits >> used, entry.extra_bits());
            used += entry.extra_bits();
            if used > bit_count {
                break Ok(Symbols::NeedInput);
            }
            if distance > filled {
                break Err(Error::damaged(
                    "a DEFLATE block copies from before its start",
                ));
            }
            bits >>= used;
            bit_count -= used;
            copy_match(buffer, filled, distance, length);
            filled += length;
            pending_length = 0;
        };

        self.bits = bits & ((1 << bit_count) - 1);
        self.bit_count = bit_count;
        self.filled = filled;
        self.pending_length = pending_length;
        *input = rest;
        outcome
    }
}

enum Symbols {
    NeedInput,
    NeedRoom,
    End,
}

#[inline(always)]
fn extra(bits: u64, count: u32) -> usize {
    (bits & ((1 << count) - 1)) as usize
}

#[inline(always)]
fn copy_match(buffer: &mut [u8], at: usize, distance: usize, length: usize) {
    let from = at - distance;
    if distance == 1 {
        let byte = buffer[from];
        buffer[at..at + length].fill(byte);
        return;
    }
    let mut copied = 0;
    while copied < length {
        let count = (distance + copied).min(length - copied);
        buffer.copy_within(from..from + count, at + copied);
        copied += count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    type Outcome = Result<Option<(Vec<u8>, usize)>, Error>;

    fn inflate_in_pieces<F: Format>(stream: &[u8], piece: usize) -> Outcome {
        let mut inflate = Inflate::<F>::new();
        let mut out = Vec::new();
        let mut at = 0usize;
        loop {
            let end = stream.len().min(at.saturating_add(piece));
            let (used, status) = inflate.step(&stream[at..end])?;
            at += used;
            out.extend_from_slice(inflate.output());
            inflate.consume(inflate.output().len());
            match status {
                Status::Done => return Ok(Some((out, at - inflate.unused_bytes()))),
                Status::NeedInput if at == stream.len() => return Ok(None),
                Status::NeedInput | Status::OutputFull => {}
            }
        }
    }

    fn inflate(stream: &[u8]) -> Option<Vec<u8>> {
        inflate_as::<Deflate>(stream)
    }

    fn inflate_as<F: Format>(stream: &[u8]) -> Option<Vec<u8>> {
        let whole = inflate_in_pieces::<F>(stream, usize::MAX);
        for piece in [1, 2, 3, 7, 9] {
            let split = inflate_in_pieces::<F>(stream, piece);
            assert_eq!(
                split.ok(),
                whole.as_ref().ok().cloned(),
                "pieces of {piece}"
            );
        }
        whole.ok().flatten().map(|(out, _)| out)
    }

    #[test]
    fn reads_each_block_type_as_zlib_writes_it() {
        assert_eq!(
            inflate(&hex("010c00f3ff73746f726564206279746573")).unwrap(),
            b"stored bytes"
        );
        assert_eq!(inflate(&hex("cb48cdc9c90700")).unwrap(), b"hello");
        assert_eq!(inflate(&hex("4b4c4a4e444200")).unwrap(), b"abcabcabcabcabc");
        assert_eq!(
            inflate(&hex(concat!(
                "6d934b0e02310c43f79ca247c8af697aa0418c34824d171c1fd8d2b78d5cd7769ceb7c1e4ddaebded6e368",
                "eb78afdbf51be93e8a7d34e161ee33ebfbcc0117c097f06d813a157261848c20d9e465921972639d90059c",
                "6e416150dee4288290059cdde0f73e406792a324e420ce41bf17e99ce468266e936252a14455297cc53da9",
                "d14ad571fb8145e9d8a9c4fa25367550a7b5021b487762821d54bc3d13e03517d060214add266f96881dc8",
                "5ba861925e476fae94c3f796e8c29cf2f5f8dbc507"
            )))
            .unwrap(),
            text()
        );
    }

    #[test]
    fn stops_at_the_end_of_the_stream_and_reports_what_follows_as_unused() {
        let mut stream = hex("cb48cdc9c90700");
        stream.extend_from_slice(b"what follows the stream");
        for piece in [1, 5, 8, 100] {
            let (out, used) = inflate_in_pieces::<Deflate>(&stream, piece)
                .unwrap()
                .unwrap();
            assert_eq!((out.as_slice(), used), (&b"hello"[..], 7));
        }
    }

    #[test]
    fn copies_from_before_the_output_buffer_was_reused() {
        let mut stream = Vec::new();
        let mut expected = Vec::new();
        for round in 0..9u8 {
            let block: Vec<u8> = (0..60_000u32).map(|i| (i % 251) as u8 ^ round).collect();
            if round == 0 {
                stream.push(0);
            }
            stream.extend_from_slice(&60_000u16.to_le_bytes());
            stream.extend_from_slice(&(!60_000u16).to_le_bytes());
            stream.extend_from_slice(&block);
            expected.extend_from_slice(&block);
            // A fixed block of one match, length 3 (code 257) at distance 32768
            // (code 29, thirteen extra bits, all ones), then the end code.
            let bits: [(u32, u32); 6] = [
                (0, 1),
                (1, 2),
                (0b100_0000, 7),
                (0b10111, 5),
                (0x1fff, 13),
                (0, 7),
            ];
            let (mut value, mut count) = (0u64, 0);
            for (field, width) in bits {
                value |= u64::from(field) << count;
                count += width;
            }
            stream.extend_from_slice(&value.to_le_bytes()[..5]);
            let from = expected.len() - 32_768;
            expected.extend_from_within(from..from + 3);
        }
        stream.extend_from_slice(&hex("0000ffff010000ffff"));
        assert!(inflate(&stream).unwrap() == expected);
    }

    #[test]
    fn needs_more_input_when_the_stream_is_cut_anywhere() {
        let stream = hex("0cc2010d00000082b0ac4aff0eb07d27060000ffff");
        assert_eq!(inflate(&stream).unwrap(), b"abcabc");
        for cut in 0..stream.len() {
            assert!(
                matches!(inflate_in_pieces::<Deflate>(&stream[..cut], 64), Ok(None)),
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn accepts_the_32_distance_codes_rfc_1951_allows() {
        let stream = hex(concat!(
            "05fe01240000000000f8ffffffffffffffffffffffffffffffffffffffffffff",
            "ffffffffffffffffff07000000fc03"
        ));
        assert_eq!(inflate(&stream).unwrap(), b"");
    }

    #[test]
    fn rejects_the_invalid_streams_of_zlibs_infcover() {
        for stream in [
            "0000000000",
            "06",
            "fc0000",
            "0400feff",
            "0400244900",
            "040024e9ffff",
            "040024e9ff6d",
            "048049922449922471ffff931100",
            "04804992244992240fb4ffffc384",
            "04c0810800000000207feb0b0000",
            "027effff",
            "0cc081000000000090ff6b0400",
        ] {
            assert!(
                inflate_in_pieces::<Deflate>(&hex(stream), usize::MAX).is_err(),
                "{stream}"
            );
            assert!(
                inflate_in_pieces::<Deflate>(&hex(stream), 1).is_err(),
                "{stream} in pieces"
            );
        }
    }

    #[test]
    fn reads_the_valid_streams_of_zlibs_infcover() {
        for (stream, length) in [
            ("0300", 0),
            ("010100feff00", 1),
            ("05c0210d00000080b0fe6d2f916c", 0),
            ("05e0819124cbb22c49e20f2e8b9a47569ffbfeecd2ff1f", 0),
            ("edc001010000004020ff571b422c4f", 516),
            ("edcfc1b12c4710c430fa6f351d0182593dfbbe2e2afc0f0c", 518),
        ] {
            let out = inflate(&hex(stream)).unwrap();
            assert_eq!(out.len(), length, "{stream}");
        }
    }

    #[test]
    fn agrees_with_gos_published_streams() {
        for (stream, want) in [
            (
                "05e001000000000010000000000000000000000000000000000000000000000000000000000000000004",
                None,
            ),
            (
                "05e001040000000000000000000000000000000000000000000000000000000000000000000000000010",
                None,
            ),
            (
                "05e001000000000000000000000000000000000000000000000000000000000000000000000000000010",
                None,
            ),
            (
                concat!(
                    "000100feff000de0010400000000100000000000000000000000000000000000",
                    "0000000000000000000000000000002c"
                ),
                None,
            ),
            (
                concat!(
                    "05e001240000000000fcffffffffffffffffffffffffffffffffffffffffffff",
                    "fffffffffcffffffff07f00f"
                ),
                None,
            ),
            (
                concat!(
                    "05e001240000000000f8ffffffffffffffffffffffffffffffffffffffffffff",
                    "ffffffffffffffffff07f00f"
                ),
                Some("01"),
            ),
            (
                concat!(
                    "000100feff000de0010400000000100000000000000000000000000000000000",
                    "0000000000000000000000000000003c"
                ),
                Some("00000000"),
            ),
            ("33180700", None),
            ("344c4a4e494d4b070000ff2e2eff2e2e2e2e2eff", None),
            (
                "0cc2010d00000082b0ac4aff0eb07d27060000ffff",
                Some("616263616263"),
            ),
            ("010100feff11", Some("11")),
            ("05c0070600000080400fff37a0ca", Some("")),
            (
                concat!(
                    "050fb109c020cca5d017dcbca044881ee1034ec149c8980bbc413c2ab35be9dc",
                    "b1473449922449922411202306ee97b0383a521b4ffdcf3217f9f7d3adb701"
                ),
                Some(concat!(
                    "3130303634342068652e706870005d05355f7ed957ff084a90925d19e3ebc6d0",
                    "c6d7"
                )),
            ),
        ] {
            assert_eq!(inflate(&hex(stream)), want.map(hex), "{stream}");
        }
    }

    /// Raw data of a zip 7-Zip wrote with `-mm=Deflate64 -mx=9`.
    const DEFLATE64_TEXT: &str = concat!(
        "6d92310e02310c047b5e912738f6c6891f74082404cd153c1f89f232ed68b3f6",
        "c6fb7abe8f66ed736fe7e368e7f13d6f7fd477a41d153ccc9df9d859804ee097",
        "307675986b94c24929014cca5214c6072524e502cf70014cfa6f4a24917281e7",
        "f0023861cfa44449cae90590a62fdab32851255ed3457415d03e12a8fb205aa4",
        "0dbcbeb028033b956644b1a933c977091b18542cc30ef68e75b5021a26a0b20e",
        "7450364fd44ef45db843d1be81d9a207695d0534524075b9c50f"
    );

    fn text() -> Vec<u8> {
        let lines = (0..60).map(|i| format!("line {} of the text\n", i * i));
        lines.collect::<String>().into_bytes()
    }

    #[test]
    fn reads_deflate64_as_7_zip_writes_it() {
        let stream = hex(DEFLATE64_TEXT);
        assert_eq!(inflate_as::<Deflate64>(&stream).unwrap(), text());
        for cut in 0..stream.len() {
            let cut_short = inflate_in_pieces::<Deflate64>(&stream[..cut], 64);
            assert!(matches!(cut_short, Ok(None)), "cut at {cut}");
        }
    }

    /// Two stored blocks and a dynamic one, where the codes 285, 30 and 31 are
    /// fifteen bits long. The longest match starts at each bit of a byte. 7-Zip
    /// 26.03 unpacks it to the same bytes.
    #[test]
    fn reads_the_longest_and_furthest_matches_of_deflate64() {
        let last = hex(concat!(
            "edffdb922449922ccb22b1a87964f5ac0d000000000000000000000000000000",
            "0000000000000000000000000000000000000000000000000000000000000000",
            "0000000000000000000000000000000000000000000000000000000000000000",
            "0000000000000000000000000000000000000000000000000000000000000000",
            "0000000000000000007000000000000000000000000000000e00000000000000",
            "00128b9a4756cfdae7fcfffffffffffffffeffffffffffff7fffffffffffffff",
            "bfffffffffffffffdfffffffffffffffeffffffffffffffff7ffffffffffffff",
            "fbfffffffffffffffdff6924fe7faaeaff1f00e0ff0f00fcff00"
        ));
        let mut expected: Vec<u8> = (0..65_535u32).map(|i| (i % 251) as u8).collect();
        let mut stream = b"\0\xff\xff\0\0".to_vec();
        stream.extend_from_slice(&expected);
        stream.extend_from_slice(b"\0\x01\0\xfe\xff\x07");
        stream.extend_from_slice(&last);

        expected.push(7);
        let longest = [(3 + 0xffff, 65_536, Some(2)); 8];
        let others = [(3 + 0x1234, 32_769 + 0x2aaa, None), (3, 49_153, None)];
        for (length, distance, literal) in longest.into_iter().chain(others) {
            for _ in 0..length {
                expected.push(expected[expected.len() - distance]);
            }
            expected.extend(literal);
        }
        assert!(inflate_as::<Deflate64>(&stream).unwrap() == expected);
        assert!(inflate(&stream).is_none());
    }

    #[test]
    fn starts_anew_after_a_reset_anywhere() {
        let stream = hex(DEFLATE64_TEXT);
        let mut inflate = Inflate::<Deflate64>::new();
        for cut in 0..stream.len() {
            inflate.step(&stream[..cut]).unwrap();
            inflate.reset();
            let (_, status) = inflate.step(&stream).unwrap();
            assert_eq!(status, Status::Done);
            assert!(inflate.output() == text(), "after {cut}");
            inflate.reset();
        }
    }

    #[test]
    fn rejects_what_no_deflate64_stream_holds() {
        for (case, stream) in [
            ("a match from before the start", "030200"),
            ("length code 286", "1b0300"),
            ("287 length codes", "f500000000000000000000"),
            ("block type 3", "07"),
        ] {
            let result = inflate_in_pieces::<Deflate64>(&hex(stream), usize::MAX);
            assert!(result.is_err(), "{case}");
        }
    }
}
