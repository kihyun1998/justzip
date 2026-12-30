use std::io::Read;
use std::time::{Duration, SystemTime};

use crate::Error;
use crate::crc32::Crc32;
use crate::deflate::{Inflate, Status};
use crate::options::Progress;
use crate::stream::{ByteStream, Source};

const MAGIC: [u8; 2] = [0x1f, 0x8b];
const DEFLATE: u8 = 8;
const MAX_NAME: usize = 64 * 1024;

const HAS_CHECKSUM: u8 = 1 << 1;
const HAS_EXTRA: u8 = 1 << 2;
const HAS_NAME: u8 = 1 << 3;
const HAS_COMMENT: u8 = 1 << 4;
const RESERVED: u8 = 0b1110_0000;

/// The header of a gzip member (RFC 1952, section 2.3).
pub(crate) struct Header {
    pub(crate) name: Option<Vec<u8>>,
    pub(crate) modified: Option<SystemTime>,
}

enum State {
    Data,
    Trailer,
    End,
}

pub(crate) struct Gzip<'a, R> {
    source: Source<'a, R>,
    header: Header,
    inflate: Inflate,
    checksum: Crc32,
    length: u32,
    state: State,
}

impl<'a, R: Read> Gzip<'a, R> {
    pub(crate) fn new(reader: R, progress: Option<Progress<'a>>) -> Result<Self, Error> {
        let mut source = Source::new(reader, progress);
        let header = read_header(&mut source)?;
        Ok(Self {
            source,
            header,
            inflate: Inflate::new(),
            checksum: Crc32::default(),
            length: 0,
            state: State::Data,
        })
    }

    pub(crate) fn header(&self) -> &Header {
        &self.header
    }

    fn read_trailer(&mut self) -> Result<(), Error> {
        let mut trailer = [0; 8];
        if self.source.read_full(&mut trailer)? < trailer.len() {
            return Err(truncated());
        }
        let [a, b, c, d, e, f, g, h] = trailer;
        if u32::from_le_bytes([a, b, c, d]) != self.checksum.value() {
            return Err(Error::damaged("the content does not match its checksum"));
        }
        if u32::from_le_bytes([e, f, g, h]) != self.length {
            return Err(Error::damaged(
                "the content does not have its recorded length",
            ));
        }
        Ok(())
    }

    fn next_member(&mut self) -> Result<bool, Error> {
        if self.source.fill()?.first() == Some(&MAGIC[0]) {
            read_header(&mut self.source)?;
            self.inflate.reset();
            self.checksum = Crc32::default();
            self.length = 0;
            return Ok(true);
        }
        loop {
            let padding = self.source.fill()?;
            if padding.is_empty() {
                return Ok(false);
            }
            if padding.iter().any(|&byte| byte != 0) {
                return Err(Error::damaged("something else follows the gzip data"));
            }
            let count = padding.len();
            self.source.consume(count);
        }
    }
}

impl<R: Read> ByteStream for Gzip<'_, R> {
    fn fill(&mut self) -> Result<&[u8], Error> {
        while self.inflate.output().is_empty() {
            match self.state {
                State::Data => {
                    let input = self.source.fill()?;
                    let at_end = input.is_empty();
                    let (used, status) = self.inflate.step(input)?;
                    self.source.consume(used);
                    let output = self.inflate.output();
                    self.checksum.update(output);
                    self.length = self.length.wrapping_add(output.len() as u32);
                    match status {
                        Status::Done => {
                            self.source.unread(self.inflate.unused_bytes());
                            self.state = State::Trailer;
                        }
                        Status::NeedInput if at_end => return Err(truncated()),
                        Status::NeedInput | Status::OutputFull => {}
                    }
                }
                State::Trailer => {
                    self.read_trailer()?;
                    self.state = if self.next_member()? {
                        State::Data
                    } else {
                        State::End
                    };
                }
                State::End => return Ok(&[]),
            }
        }
        Ok(self.inflate.output())
    }

    fn consume(&mut self, count: usize) {
        self.inflate.consume(count);
    }

    fn report(&mut self) -> Result<(), Error> {
        self.source.report()
    }
}

fn truncated() -> Error {
    Error::damaged("the gzip data is cut short")
}

fn read_header(source: &mut impl ByteStream) -> Result<Header, Error> {
    let mut reader = HeaderReader {
        source,
        checksum: Crc32::default(),
    };
    let start: [u8; 10] = reader.array()?;
    let [_, _, method, flags, a, b, c, d, _, _] = start;
    if start[..2] != MAGIC {
        return Err(Error::damaged("there is no gzip header"));
    }
    if method != DEFLATE {
        return Err(Error::unsupported(
            "a gzip compression method other than DEFLATE",
        ));
    }
    if flags & RESERVED != 0 {
        return Err(Error::unsupported("a gzip header with reserved flags"));
    }
    if flags & HAS_EXTRA != 0 {
        for _ in 0..u16::from_le_bytes(reader.array()?) {
            reader.array::<1>()?;
        }
    }
    let name = if flags & HAS_NAME != 0 {
        let mut name = Vec::new();
        loop {
            let [byte] = reader.array()?;
            if byte == 0 {
                break;
            }
            if name.len() == MAX_NAME {
                return Err(Error::unsupported("a gzip header with a name over 64 KiB"));
            }
            name.push(byte);
        }
        Some(name)
    } else {
        None
    };
    if flags & HAS_COMMENT != 0 {
        while reader.array()? != [0] {}
    }
    if flags & HAS_CHECKSUM != 0 {
        let expected = reader.checksum.value() as u16;
        if u16::from_le_bytes(reader.array()?) != expected {
            return Err(Error::damaged(
                "the gzip header does not match its checksum",
            ));
        }
    }
    let modified = match u32::from_le_bytes([a, b, c, d]) {
        0 => None,
        seconds => Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds.into())),
    };
    Ok(Header { name, modified })
}

struct HeaderReader<'s, S> {
    source: &'s mut S,
    checksum: Crc32,
}

impl<S: ByteStream> HeaderReader<'_, S> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut bytes = [0; N];
        if self.source.read_full(&mut bytes)? < N {
            return Err(truncated());
        }
        self.checksum.update(&bytes);
        Ok(bytes)
    }
}
