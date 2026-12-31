mod directory;
mod extra;

use std::io::{Read, Seek};
use std::time::SystemTime;

use directory::{Record, Size};
use extra::LittleEndian;

use crate::crc32::Crc32;
use crate::deflate::{Deflate, Deflate64, Format, Inflate};
use crate::encoding::NameReader;
use crate::name::{ArchivePath, MAX_PATH, check_length};
use crate::options::Progress;
use crate::stream::{ByteStream, Source};
use crate::time::LocalTimes;
use crate::{Error, SkipReason};

const LOCAL_HEADER: &[u8] = b"PK\x03\x04";
const LOCAL_HEADER_LENGTH: usize = 30;

const ENCRYPTED: u16 = 1;
const STRONGLY_ENCRYPTED: u16 = 1 << 6;

const AES: u16 = 99;

const MS_DOS: u8 = 0;
const UNIX: u8 = 3;
const DARWIN: u8 = 19;
const MS_DOS_FOLDER: u32 = 0x10;

pub(crate) struct Zip<'a, R> {
    source: Source<'a, R>,
    inflate: Option<Inflate<Deflate>>,
    inflate64: Option<Inflate<Deflate64>>,
}

pub(crate) struct Entry {
    pub(crate) path: ArchivePath,
    pub(crate) kind: Kind,
    pub(crate) mode: Option<u32>,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) obstacle: Option<SkipReason>,
    method: u16,
    header: u64,
    stored: u64,
    expected: Expected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Folder,
    SymbolicLink,
    Special,
}

#[derive(Clone, Copy)]
struct Expected {
    checksum: u32,
    size: Size,
}

impl<'a, R: Read + Seek> Zip<'a, R> {
    pub(crate) fn new(archive: R, progress: Option<Progress<'a>>) -> Result<Self, Error> {
        Ok(Self {
            source: Source::seekable(archive, progress)?,
            inflate: None,
            inflate64: None,
        })
    }

    pub(crate) fn entries(
        &mut self,
        names: &mut NameReader<'_>,
        times: &mut LocalTimes<'_>,
        mut check: impl FnMut(&Entry) -> Result<(), Error>,
    ) -> Result<Vec<Entry>, Error> {
        let length = self.source.length();
        let mut entries = Vec::new();
        directory::read(&mut self.source, |record| {
            let entry = Entry::new(&record, names, times)?;
            if entry.has_content() && !entry.fits(length) {
                return Err(Error::damaged("the content of an entry is cut short"));
            }
            check(&entry)?;
            entries.push(entry);
            Ok(())
        })?;
        Ok(entries)
    }

    pub(crate) fn content(&mut self, entry: &Entry) -> Result<Content<'_, 'a, R>, Error> {
        self.source.seek_to(entry.header)?;
        let mut header = [0; LOCAL_HEADER_LENGTH];
        let read = self.source.read_full(&mut header)?;
        let lengths = (header[..read].strip_prefix(LOCAL_HEADER)).and_then(|header| {
            let mut fields = LittleEndian(header.get(22..)?);
            Some(u64::from(fields.u16()?) + u64::from(fields.u16()?))
        });
        let lengths = lengths
            .ok_or_else(|| Error::damaged("an entry is not where the directory says it is"))?;
        self.source
            .seek_to(entry.header + LOCAL_HEADER_LENGTH as u64 + lengths)?;
        Ok(Content {
            stored: Stored {
                source: &mut self.source,
                left: entry.stored,
            },
            decoder: match entry.method {
                _ if entry.stored == 0 => Decoder::None,
                8 => Decoder::Deflate(ready(&mut self.inflate)),
                9 => Decoder::Deflate64(ready(&mut self.inflate64)),
                _ => Decoder::None,
            },
            checksum: Crc32::default(),
            size: 0,
            expected: entry.expected,
        })
    }

    pub(crate) fn link_target(
        &mut self,
        entry: &Entry,
        names: &mut NameReader<'_>,
    ) -> Result<Vec<u8>, Error> {
        let mut target = vec![0; MAX_PATH + 1];
        let read = self.content(entry)?.read_full(&mut target)?;
        target.truncate(read);
        if read > MAX_PATH {
            return Ok(target);
        }
        Ok(names.zip_name(target))
    }

    pub(crate) fn show_progress(&mut self) -> Result<(), Error> {
        self.source.show_progress()
    }
}

fn ready<F: Format>(inflate: &mut Option<Inflate<F>>) -> &mut Inflate<F> {
    let inflate = inflate.get_or_insert_with(Inflate::new);
    inflate.reset();
    inflate
}

impl Entry {
    fn new(
        record: &Record<'_>,
        names: &mut NameReader<'_>,
        times: &mut LocalTimes<'_>,
    ) -> Result<Self, Error> {
        check_length(record.name)?;
        let unicode_path = record.extra.unicode_path(record.name);
        let path = names.zip_path(record.name, unicode_path, record.host == MS_DOS);
        let unix_mode = matches!(record.host, UNIX | DARWIN)
            .then_some(record.attributes >> 16)
            .filter(|&mode| mode != 0);
        let kind = kind_of(record, &path.text, unix_mode);
        if kind == Kind::Folder && !record.size.matches(0) {
            return Err(Error::damaged("a folder has content"));
        }
        let modified = (record.extra.modified()).or_else(|| times.ms_dos(record.date, record.time));
        Ok(Self {
            path,
            kind,
            mode: unix_mode.map(|mode| mode & 0o7777),
            modified,
            obstacle: obstacle(record).filter(|_| kind != Kind::Folder),
            method: record.method,
            header: record.header,
            stored: record.stored,
            expected: Expected {
                checksum: record.checksum,
                size: record.size,
            },
        })
    }

    fn has_content(&self) -> bool {
        matches!(self.kind, Kind::File | Kind::SymbolicLink)
    }

    fn fits(&self, length: u64) -> bool {
        (self.header.checked_add(LOCAL_HEADER_LENGTH as u64))
            .and_then(|start| start.checked_add(self.stored))
            .is_some_and(|end| end <= length)
    }
}

fn kind_of(record: &Record<'_>, path: &[u8], unix_mode: Option<u32>) -> Kind {
    if record.name.ends_with(b"/") || path.ends_with(b"/") {
        return Kind::Folder;
    }
    match unix_mode.unwrap_or(0) & 0o170_000 {
        0o040_000 => Kind::Folder,
        0o120_000 => Kind::SymbolicLink,
        0o020_000 | 0o060_000 | 0o140_000 => Kind::Special,
        0 if record.attributes & MS_DOS_FOLDER != 0 && record.size.matches(0) => Kind::Folder,
        _ => Kind::File,
    }
}

fn obstacle(record: &Record<'_>) -> Option<SkipReason> {
    let is_encrypted = record.flags & ENCRYPTED != 0;
    if record.flags & STRONGLY_ENCRYPTED != 0 {
        return Some(SkipReason::UnsupportedEncryption);
    }
    let method = match record.method {
        AES if is_encrypted => record.extra.method_inside_aes(),
        method => Some(method),
    };
    match method {
        Some(0 | 8 | 9) => is_encrypted.then_some(SkipReason::PasswordRequired),
        _ => Some(SkipReason::UnsupportedMethod),
    }
}

pub(crate) struct Content<'z, 'a, R> {
    stored: Stored<'z, 'a, R>,
    decoder: Decoder<'z>,
    checksum: Crc32,
    size: u64,
    expected: Expected,
}

enum Decoder<'z> {
    None,
    Deflate(&'z mut Inflate<Deflate>),
    Deflate64(&'z mut Inflate<Deflate64>),
}

impl<R: Read> ByteStream for Content<'_, '_, R> {
    fn fill(&mut self) -> Result<&[u8], Error> {
        let bytes = match &mut self.decoder {
            Decoder::None => self.stored.fill()?,
            Decoder::Deflate(inflate) => decoded(inflate, &mut self.stored)?,
            Decoder::Deflate64(inflate) => decoded(inflate, &mut self.stored)?,
        };
        if bytes.is_empty() {
            if self.checksum.value() != self.expected.checksum {
                return Err(Error::damaged("the checksum of an entry does not match"));
            }
            if !self.expected.size.matches(self.size) {
                return Err(Error::damaged("an entry has not its recorded size"));
            }
        }
        Ok(bytes)
    }

    fn consume(&mut self, count: usize) {
        match &mut self.decoder {
            Decoder::None => {
                self.checksum
                    .update(&self.stored.source.buffered()[..count]);
                self.stored.consume(count);
            }
            Decoder::Deflate(inflate) => {
                self.checksum.update(&inflate.output()[..count]);
                inflate.consume(count);
            }
            Decoder::Deflate64(inflate) => {
                self.checksum.update(&inflate.output()[..count]);
                inflate.consume(count);
            }
        }
        self.size += count as u64;
    }

    fn show_progress(&mut self) -> Result<(), Error> {
        self.stored.show_progress()
    }
}

fn decoded<'i, F: Format>(
    inflate: &'i mut Inflate<F>,
    stored: &mut impl ByteStream,
) -> Result<&'i [u8], Error> {
    if inflate.output().is_empty() {
        inflate.read_from(stored)?;
    }
    Ok(inflate.output())
}

struct Stored<'z, 'a, R> {
    source: &'z mut Source<'a, R>,
    left: u64,
}

impl<R: Read> ByteStream for Stored<'_, '_, R> {
    fn fill(&mut self) -> Result<&[u8], Error> {
        let bytes = self.source.fill()?;
        if bytes.is_empty() {
            return Err(Error::damaged("the content of an entry is cut short"));
        }
        let count = usize::try_from(self.left).map_or(bytes.len(), |left| left.min(bytes.len()));
        Ok(&bytes[..count])
    }

    fn consume(&mut self, count: usize) {
        self.source.consume(count);
        self.left -= count as u64;
    }

    fn show_progress(&mut self) -> Result<(), Error> {
        self.source.show_progress()
    }
}
