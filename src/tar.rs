mod header;
mod pax;
mod sparse;

use std::time::SystemTime;

use crate::Error;
use crate::stream::ByteStream;
use header::{BLOCK, Block, Flavor, Header};
use pax::Attributes;
use sparse::{Extent, Map, Stretch, wrong_map};

const MAX_METADATA: u64 = 8 * 1024 * 1024;

pub(crate) struct Entry {
    pub(crate) path: Vec<u8>,
    pub(crate) kind: Kind,
    pub(crate) mode: Option<u32>,
    pub(crate) modified: Option<SystemTime>,
}

pub(crate) enum Kind {
    File { unknown_type: Option<u8> },
    Folder,
    SymbolicLink { target: Vec<u8> },
    HardLink { target: Vec<u8> },
    Special,
}

pub(crate) enum Piece<'t> {
    Data(&'t [u8]),
    Zeros(u64),
    End,
}

pub(crate) fn starts_with_tar(stream: &mut impl ByteStream) -> Result<bool, Error> {
    let mut block = [0; BLOCK];
    Ok(stream.read_full(&mut block)? == BLOCK && Header::parse(&block).is_some())
}

pub(crate) struct Tar<S> {
    stream: S,
    peeked: Option<Block>,
    started: bool,
    seen_pax: bool,
    global: Attributes,
    stored: u64,
    padding: u64,
    metadata: u64,
    map: Option<Map>,
}

impl<S: ByteStream> Tar<S> {
    pub(crate) fn new(stream: S) -> Self {
        Self {
            stream,
            peeked: None,
            started: false,
            seen_pax: false,
            global: Attributes::default(),
            stored: 0,
            padding: 0,
            metadata: 0,
            map: None,
        }
    }

    pub(crate) fn show_progress(&mut self) -> Result<(), Error> {
        self.stream.show_progress()
    }

    pub(crate) fn drain(mut self) -> Result<(), Error> {
        loop {
            let count = self.stream.fill()?.len();
            if count == 0 {
                return Ok(());
            }
            self.stream.consume(count);
            self.stream.show_progress()?;
        }
    }

    pub(crate) fn next_entry(&mut self) -> Result<Option<Entry>, Error> {
        self.metadata = 0;
        let mut long_path = None;
        let mut long_target = None;
        let mut attributes: Option<Attributes> = None;
        loop {
            self.skip_data()?;
            let Some(block) = self.next_header()? else {
                if long_path.is_some() || long_target.is_some() || attributes.is_some() {
                    return Err(truncated());
                }
                return Ok(None);
            };
            let header = Header::parse(&block)
                .ok_or(Error::damaged("a tar header does not match its checksum"))?;
            match header.kind() {
                b'L' => long_path = Some(self.read_long_name(&header)?),
                b'K' => long_target = Some(self.read_long_name(&header)?),
                b'x' | b'X' => {
                    let records = self.read_metadata(&header)?;
                    let known = attributes.get_or_insert_with(|| self.global.clone());
                    known.apply(&records)?;
                    self.seen_pax = true;
                }
                b'g' => {
                    let records = self.read_metadata(&header)?;
                    self.global.apply(&records)?;
                    self.global.sparse = None;
                    self.seen_pax = true;
                }
                b'V' => self.expect_data(header.size()?),
                _ => {
                    let mut attributes = attributes.unwrap_or_else(|| self.global.clone());
                    if long_path.is_some() {
                        attributes.path = long_path;
                    }
                    if long_target.is_some() {
                        attributes.link_target = long_target;
                    }
                    return self.entry(&header, attributes).map(Some);
                }
            }
        }
    }

    fn entry(&mut self, header: &Header<'_>, attributes: Attributes) -> Result<Entry, Error> {
        let mut path = attributes.path.unwrap_or_else(|| header.path());
        let target = attributes
            .link_target
            .unwrap_or_else(|| header.link_target());
        let modified = attributes.modified.unwrap_or_else(|| header.modified());
        let size = || attributes.size.map_or_else(|| header.size(), Ok);

        let kind = match header.kind() {
            b'1' => {
                self.expect_hard_link_data(size()?)?;
                Kind::HardLink { target }
            }
            b'2' => Kind::SymbolicLink { target },
            b'3' | b'4' | b'6' => Kind::Special,
            b'A' | b'M' => {
                self.expect_data(size()?);
                Kind::Special
            }
            b'5' => Kind::Folder,
            b'D' => {
                self.expect_data(size()?);
                Kind::Folder
            }
            b'S' => {
                self.expect_data(size()?);
                self.read_old_sparse_map(header)?;
                Kind::File { unknown_type: None }
            }
            kind => {
                self.expect_data(size()?);
                let unknown_type = Some(kind).filter(|kind| !matches!(kind, 0 | b'0' | b'7'));
                if let Some(sparse) = attributes.sparse {
                    if let Some(name) = self.read_pax_sparse_map(sparse)? {
                        path = name;
                    }
                    Kind::File { unknown_type }
                } else if path.ends_with(b"/") && self.stored == 0 {
                    Kind::Folder
                } else {
                    Kind::File { unknown_type }
                }
            }
        };
        Ok(Entry {
            path,
            kind,
            mode: header.mode(),
            modified,
        })
    }

    pub(crate) fn piece(&mut self) -> Result<Piece<'_>, Error> {
        let wanted = match &mut self.map {
            None => self.stored,
            Some(map) => match map.next() {
                Stretch::Data(count) => count,
                Stretch::Hole(count) => return Ok(Piece::Zeros(count)),
                Stretch::End => 0,
            },
        };
        if wanted == 0 {
            return Ok(Piece::End);
        }
        let bytes = self.stream.fill()?;
        if bytes.is_empty() {
            return Err(truncated());
        }
        let count = usize::try_from(wanted).map_or(bytes.len(), |wanted| wanted.min(bytes.len()));
        Ok(Piece::Data(&bytes[..count]))
    }

    pub(crate) fn advance_data(&mut self, count: usize) {
        self.stream.consume(count);
        self.stored -= count as u64;
        self.advance_zeros(count as u64);
    }

    pub(crate) fn advance_zeros(&mut self, count: u64) {
        if let Some(map) = &mut self.map {
            map.advance(count);
        }
    }

    fn expect_data(&mut self, size: u64) {
        self.stored = size;
        self.padding = size.wrapping_neg() % BLOCK as u64;
        self.map = None;
    }

    fn skip_data(&mut self) -> Result<(), Error> {
        let mut left = u128::from(self.stored) + u128::from(self.padding);
        self.expect_data(0);
        while left > 0 {
            let bytes = self.stream.fill()?;
            if bytes.is_empty() {
                return Err(truncated());
            }
            let count = usize::try_from(left).map_or(bytes.len(), |left| left.min(bytes.len()));
            self.stream.consume(count);
            self.stream.show_progress()?;
            left -= count as u128;
        }
        Ok(())
    }

    fn next_block(&mut self) -> Result<Option<Block>, Error> {
        if let Some(block) = self.peeked.take() {
            return Ok(Some(block));
        }
        let mut block = [0; BLOCK];
        match self.stream.read_full(&mut block)? {
            0 => Ok(None),
            BLOCK => Ok(Some(block)),
            _ => Err(truncated()),
        }
    }

    fn next_header(&mut self) -> Result<Option<Block>, Error> {
        let block = self.next_block()?;
        match block {
            None if !self.started => Err(Error::damaged("there is no tar header")),
            None => Ok(None),
            Some(block) if is_zero(&block) => match self.next_block()? {
                Some(block) if !is_zero(&block) => {
                    Err(Error::damaged("a tar goes on after a block of zeros"))
                }
                _ => Ok(None),
            },
            Some(block) => {
                self.started = true;
                Ok(Some(block))
            }
        }
    }

    fn count_metadata(&mut self, size: u64) -> Result<(), Error> {
        self.metadata = self.metadata.saturating_add(size);
        if self.metadata > MAX_METADATA {
            return Err(Error::unsupported(
                "over 8 MiB of tar metadata for one entry",
            ));
        }
        Ok(())
    }

    fn read_metadata(&mut self, header: &Header<'_>) -> Result<Vec<u8>, Error> {
        let size = header.size()?;
        self.count_metadata(size)?;
        self.expect_data(size);
        let mut data = Vec::new();
        loop {
            match self.piece()? {
                Piece::Data(bytes) => {
                    data.extend_from_slice(bytes);
                    let count = bytes.len();
                    self.advance_data(count);
                }
                _ => return Ok(data),
            }
        }
    }

    fn read_long_name(&mut self, header: &Header<'_>) -> Result<Vec<u8>, Error> {
        let mut name = self.read_metadata(header)?;
        name.truncate(header::text(&name).len());
        Ok(name)
    }

    /// Expects the data of a hard link that records a size, where there is any.
    /// POSIX allows it in the pax format only; older writers record the size of
    /// the file linked to and store nothing.
    fn expect_hard_link_data(&mut self, size: u64) -> Result<(), Error> {
        if size == 0 || self.seen_pax {
            self.expect_data(size);
            return Ok(());
        }
        match self.next_block()? {
            Some(block) if !is_zero(&block) && Header::parse(&block).is_none() => {
                self.expect_data(size.saturating_sub(BLOCK as u64));
            }
            block => self.peeked = block,
        }
        Ok(())
    }

    fn read_old_sparse_map(&mut self, header: &Header<'_>) -> Result<(), Error> {
        if header.flavor() != Flavor::Gnu {
            return Err(Error::unsupported("a sparse file in the star format"));
        }
        let sparse = header.sparse()?;
        let mut extents = Vec::new();
        add_extents(&mut extents, sparse.extents)?;
        let mut more = sparse.has_more;
        while more {
            self.count_metadata(BLOCK as u64)?;
            let block = self.next_block()?.ok_or_else(truncated)?;
            add_extents(&mut extents, &block[..504])?;
            more = block[504] != 0;
        }
        self.map = Some(Map::new(extents, sparse.size, self.stored)?);
        Ok(())
    }

    fn read_pax_sparse_map(&mut self, sparse: pax::Sparse) -> Result<Option<Vec<u8>>, Error> {
        let numbers = match sparse.version {
            (0, 0 | 1) => sparse.map,
            (1, 0) => self.read_stored_numbers()?,
            _ => return Err(Error::unsupported("a sparse file in an unknown GNU format")),
        };
        if numbers.len() % 2 != 0 {
            return Err(wrong_map());
        }
        let extents = numbers
            .chunks_exact(2)
            .map(|pair| Extent {
                offset: pair[0],
                length: pair[1],
            })
            .collect();
        let size = sparse.size.ok_or_else(wrong_map)?;
        self.map = Some(Map::new(extents, size, self.stored)?);
        Ok(sparse.path)
    }

    /// Reads the map that version 1.0 stores before the data: decimal numbers,
    /// one a line, the first the count of pairs that follow, then zeros up to
    /// the end of the block.
    fn read_stored_numbers(&mut self) -> Result<Vec<u64>, Error> {
        let mut numbers = Vec::new();
        let mut wanted = None;
        let mut line = Vec::new();
        loop {
            self.count_metadata(BLOCK as u64)?;
            self.stored = self
                .stored
                .checked_sub(BLOCK as u64)
                .ok_or_else(wrong_map)?;
            let block = self.next_block()?.ok_or_else(truncated)?;
            for &byte in &block {
                if byte != b'\n' {
                    line.push(byte);
                    continue;
                }
                let number = pax::integer(&line)?;
                line.clear();
                match wanted {
                    None => wanted = Some(number.checked_mul(2).ok_or_else(wrong_map)?),
                    Some(_) => numbers.push(number),
                }
                if wanted == Some(numbers.len() as u64) {
                    return Ok(numbers);
                }
            }
        }
    }
}

fn add_extents(extents: &mut Vec<Extent>, entries: &[u8]) -> Result<(), Error> {
    for entry in entries.chunks_exact(24) {
        if entry[0] == 0 {
            break;
        }
        extents.push(Extent {
            offset: header::size(&entry[..12])?,
            length: header::size(&entry[12..])?,
        });
    }
    Ok(())
}

fn is_zero(block: &Block) -> bool {
    block.iter().all(|&byte| byte == 0)
}

fn truncated() -> Error {
    Error::damaged("the tar is cut short")
}
