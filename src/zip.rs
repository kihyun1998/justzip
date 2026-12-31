mod directory;
mod encryption;
mod extra;

use std::io::{Read, Seek};
use std::time::SystemTime;

use directory::{Record, Size};
#[cfg(fuzzing)]
pub(crate) use encryption::encrypt;
use encryption::{AUTHENTICATION_CODE, Cipher, Encryption, Password};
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
const HAS_DATA_DESCRIPTOR: u16 = 1 << 3;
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
    password: Option<Password>,
}

pub(crate) struct Entry {
    pub(crate) path: ArchivePath,
    pub(crate) kind: Kind,
    pub(crate) mode: Option<u32>,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) obstacle: Option<SkipReason>,
    method: u16,
    encryption: Option<Encryption>,
    header: u64,
    stored: u64,
    checksum: u32,
    size: Size,
}

/// What is read of a local header (APPNOTE, section 4.3.7).
struct LocalHeader {
    flags: u16,
    time: u16,
    checksum: u32,
    length: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Folder,
    SymbolicLink,
    Special,
}

impl<'a, R: Read + Seek> Zip<'a, R> {
    pub(crate) fn new(
        archive: R,
        progress: Option<Progress<'a>>,
        password: Option<&[u8]>,
    ) -> Result<Self, Error> {
        Ok(Self {
            source: Source::seekable(archive, progress)?,
            inflate: None,
            inflate64: None,
            password: password.map(Password::new),
        })
    }

    pub(crate) fn entries(
        &mut self,
        names: &mut NameReader<'_>,
        times: &mut LocalTimes<'_>,
        mut check: impl FnMut(&Entry) -> Result<(), Error>,
    ) -> Result<Vec<Entry>, Error> {
        let length = self.source.length();
        let has_password = self.password.is_some();
        let mut entries = Vec::new();
        directory::read(&mut self.source, |record| {
            let entry = Entry::new(&record, names, times, has_password)?;
            if entry.kind.has_content() && !entry.fits(length) {
                return Err(cut_short());
            }
            check(&entry)?;
            entries.push(entry);
            Ok(())
        })?;
        Ok(entries)
    }

    fn go_to_content(&mut self, entry: &Entry) -> Result<LocalHeader, Error> {
        self.source.seek_to(entry.header)?;
        let mut header = [0; LOCAL_HEADER_LENGTH];
        let read = self.source.read_full(&mut header)?;
        let header = LocalHeader::parse(&header[..read])
            .ok_or_else(|| Error::damaged("an entry is not where the directory says it is"))?;
        self.source.seek_to(entry.header + header.length)?;
        Ok(header)
    }

    pub(crate) fn password_fits(&mut self, entry: &Entry) -> Result<Option<bool>, Error> {
        let Some(encryption) = entry.encryption else {
            return Ok(None);
        };
        entry.content_length()?;
        let check_byte = self.go_to_content(entry)?.check_byte();
        let start = self.encryption_start(encryption)?;
        Ok(Some(encryption.fits(self.password(), start, check_byte)))
    }

    fn encryption_start(&mut self, encryption: Encryption) -> Result<Vec<u8>, Error> {
        let mut start = vec![0; encryption.start_length()];
        if self.source.read_full(&mut start)? < start.len() {
            return Err(cut_short());
        }
        Ok(start)
    }

    fn password(&self) -> &Password {
        (self.password.as_ref()).expect("there is a password to decrypt with")
    }

    pub(crate) fn content<'z>(&'z mut self, entry: &'z Entry) -> Result<Content<'z, 'a, R>, Error> {
        let length = entry.content_length()?;
        self.go_to_content(entry)?;
        let decryption = match entry.encryption {
            Some(encryption) => {
                let start = self.encryption_start(encryption)?;
                Some(Decryption::new(encryption.cipher(self.password(), start)))
            }
            None => None,
        };
        Ok(Content {
            stored: Stored {
                source: &mut self.source,
                left: length,
                decryption,
            },
            decoder: match entry.method {
                _ if length == 0 => Decoder::None,
                8 => Decoder::Deflate(ready(&mut self.inflate)),
                9 => Decoder::Deflate64(ready(&mut self.inflate64)),
                _ => Decoder::None,
            },
            checksum: Crc32::default(),
            size: 0,
            entry,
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

    pub(crate) fn uncounted<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        self.source.count_reading(false);
        let result = read(self);
        self.source.count_reading(true);
        result
    }
}

fn cut_short() -> Error {
    Error::damaged("the content of an entry is cut short")
}

fn ready<F: Format>(inflate: &mut Option<Inflate<F>>) -> &mut Inflate<F> {
    let inflate = inflate.get_or_insert_with(Inflate::new);
    inflate.reset();
    inflate
}

impl Kind {
    fn has_content(self) -> bool {
        matches!(self, Self::File | Self::SymbolicLink)
    }
}

impl LocalHeader {
    fn parse(header: &[u8]) -> Option<Self> {
        let mut fields = LittleEndian(header.strip_prefix(LOCAL_HEADER)?);
        let _version_needed = fields.u16()?;
        let flags = fields.u16()?;
        let _method = fields.u16()?;
        let time = fields.u16()?;
        let _date = fields.u16()?;
        let checksum = fields.u32()?;
        let _sizes = fields.u64()?;
        let variable = u64::from(fields.u16()?) + u64::from(fields.u16()?);
        Some(Self {
            flags,
            time,
            checksum,
            length: LOCAL_HEADER_LENGTH as u64 + variable,
        })
    }

    fn check_byte(&self) -> u8 {
        if self.flags & HAS_DATA_DESCRIPTOR != 0 {
            (self.time >> 8) as u8
        } else {
            (self.checksum >> 24) as u8
        }
    }
}

impl Entry {
    fn new(
        record: &Record<'_>,
        names: &mut NameReader<'_>,
        times: &mut LocalTimes<'_>,
        has_password: bool,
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
        let (method, encryption, obstacle) = match coding(record, has_password) {
            Ok((method, encryption)) => (method, encryption, None),
            Err(obstacle) => (record.method, None, Some(obstacle)),
        };
        Ok(Self {
            path,
            kind,
            mode: unix_mode.map(|mode| mode & 0o7777),
            modified,
            obstacle: obstacle.filter(|_| kind != Kind::Folder),
            method,
            encryption: encryption.filter(|_| kind.has_content() && record.stored > 0),
            header: record.header,
            stored: record.stored,
            checksum: record.checksum,
            size: record.size,
        })
    }

    pub(crate) fn is_weakly_checked(&self) -> bool {
        matches!(self.encryption, Some(Encryption::ZipCrypto))
    }

    fn blame(&self, error: Error) -> Error {
        match error {
            Error::Damaged { detail } if self.encryption.is_some() => {
                Error::WrongPasswordOrDamaged {
                    name: self.path.entry_name(),
                    detail,
                }
            }
            other => other,
        }
    }

    fn content_length(&self) -> Result<u64, Error> {
        let around = (self.encryption).map_or(0, |encryption| {
            encryption.start_length() + encryption.end_length()
        });
        (self.stored.checked_sub(around as u64)).ok_or_else(cut_short)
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

fn coding(
    record: &Record<'_>,
    has_password: bool,
) -> Result<(u16, Option<Encryption>), SkipReason> {
    if record.flags & STRONGLY_ENCRYPTED != 0 {
        return Err(SkipReason::UnsupportedEncryption);
    }
    let is_encrypted = record.flags & ENCRYPTED != 0;
    let (method, encryption) = if record.method == AES && is_encrypted {
        let field = record.extra.aes().ok_or(SkipReason::UnsupportedMethod)?;
        (field.method, Encryption::aes(&field))
    } else {
        (record.method, Some(Encryption::ZipCrypto))
    };
    if !matches!(method, 0 | 8 | 9) {
        return Err(SkipReason::UnsupportedMethod);
    }
    if !is_encrypted {
        return Ok((method, None));
    }
    if !has_password {
        return Err(SkipReason::PasswordRequired);
    }
    let encryption = encryption.ok_or(SkipReason::UnsupportedEncryption)?;
    Ok((method, Some(encryption)))
}

pub(crate) struct Content<'z, 'a, R> {
    stored: Stored<'z, 'a, R>,
    decoder: Decoder<'z>,
    checksum: Crc32,
    size: u64,
    entry: &'z Entry,
}

enum Decoder<'z> {
    None,
    Deflate(&'z mut Inflate<Deflate>),
    Deflate64(&'z mut Inflate<Deflate64>),
}

impl<R: Read> ByteStream for Content<'_, '_, R> {
    fn fill(&mut self) -> Result<&[u8], Error> {
        self.advance().map_err(|error| self.entry.blame(error))?;
        Ok(self.decoder.output(&self.stored))
    }

    fn consume(&mut self, count: usize) {
        let bytes = &self.decoder.output(&self.stored)[..count];
        self.checksum.update(bytes);
        match &mut self.decoder {
            Decoder::None => self.stored.consume(count),
            Decoder::Deflate(inflate) => inflate.consume(count),
            Decoder::Deflate64(inflate) => inflate.consume(count),
        }
        self.size += count as u64;
    }

    fn show_progress(&mut self) -> Result<(), Error> {
        self.stored.show_progress()
    }
}

impl<R: Read> Content<'_, '_, R> {
    fn advance(&mut self) -> Result<(), Error> {
        let is_at_end = match &mut self.decoder {
            Decoder::None => self.stored.fill()?.is_empty(),
            Decoder::Deflate(inflate) => decoded(inflate, &mut self.stored)?.is_empty(),
            Decoder::Deflate64(inflate) => decoded(inflate, &mut self.stored)?.is_empty(),
        };
        if is_at_end {
            self.check_end()?;
        }
        Ok(())
    }

    fn check_end(&mut self) -> Result<(), Error> {
        self.stored.authenticate()?;
        let has_checksum = (self.entry.encryption).is_none_or(Encryption::has_checksum);
        if has_checksum && self.checksum.value() != self.entry.checksum {
            return Err(Error::damaged("the checksum of an entry does not match"));
        }
        if !self.entry.size.matches(self.size) {
            return Err(Error::damaged("an entry has not its recorded size"));
        }
        Ok(())
    }
}

impl Decoder<'_> {
    fn output<'o, R: Read>(&'o self, stored: &'o Stored<'_, '_, R>) -> &'o [u8] {
        match self {
            Self::None => stored.output(),
            Self::Deflate(inflate) => inflate.output(),
            Self::Deflate64(inflate) => inflate.output(),
        }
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
    decryption: Option<Decryption>,
}

struct Decryption {
    cipher: Cipher,
    decrypted: Vec<u8>,
    consumed: usize,
}

impl Decryption {
    fn new(cipher: Cipher) -> Self {
        Self {
            cipher,
            decrypted: Vec::new(),
            consumed: 0,
        }
    }

    fn refill(&mut self, encrypted: &[u8]) {
        self.decrypted.clear();
        self.decrypted.extend_from_slice(encrypted);
        self.cipher.decrypt(&mut self.decrypted);
        self.consumed = 0;
    }
}

fn first(bytes: &[u8], count: u64) -> &[u8] {
    let count = usize::try_from(count).map_or(bytes.len(), |count| count.min(bytes.len()));
    &bytes[..count]
}

impl<R: Read> Stored<'_, '_, R> {
    fn buffered(&self) -> &[u8] {
        first(self.source.buffered(), self.left)
    }

    fn take(&mut self, count: usize) {
        self.source.consume(count);
        self.left -= count as u64;
    }

    fn authenticate(&mut self) -> Result<(), Error> {
        while self.decryption.is_some() && !self.fill()?.is_empty() {
            self.consume(self.output().len());
        }
        let decryption = self.decryption.take();
        let Some(expected) = decryption.and_then(|it| it.cipher.authentication_code()) else {
            return Ok(());
        };
        let mut code = [0; AUTHENTICATION_CODE];
        self.source.read_full(&mut code)?;
        if code != expected {
            return Err(Error::damaged(
                "the authentication code of an entry does not match",
            ));
        }
        Ok(())
    }

    fn output(&self) -> &[u8] {
        match &self.decryption {
            Some(decryption) => &decryption.decrypted[decryption.consumed..],
            None => self.buffered(),
        }
    }
}

impl<R: Read> ByteStream for Stored<'_, '_, R> {
    fn fill(&mut self) -> Result<&[u8], Error> {
        if self.output().is_empty() {
            if self.source.fill()?.is_empty() {
                return Err(cut_short());
            }
            if let Some(decryption) = &mut self.decryption {
                let encrypted = first(self.source.buffered(), self.left);
                let count = encrypted.len();
                decryption.refill(encrypted);
                self.take(count);
            }
        }
        Ok(self.output())
    }

    fn consume(&mut self, count: usize) {
        match &mut self.decryption {
            Some(decryption) => decryption.consumed += count,
            None => self.take(count),
        }
    }

    fn show_progress(&mut self) -> Result<(), Error> {
        self.source.show_progress()
    }
}
