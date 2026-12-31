use std::time::SystemTime;

use crate::crc32::Crc32;
use crate::time::since_1970;

const ZIP64: u16 = 0x0001;
const NTFS: u16 = 0x000a;
const PKWARE_UNIX: u16 = 0x000d;
const EXTENDED_TIMESTAMP: u16 = 0x5455;
const OLD_INFO_ZIP_UNIX: u16 = 0x5855;
const UNICODE_PATH: u16 = 0x7075;
const AES: u16 = 0x9901;

const MODIFIED: u8 = 1;
const FROM_1601_TO_1970: i64 = 11_644_473_600;
const NTFS_TICKS: u64 = 10_000_000;

#[derive(Clone, Copy)]
pub(super) struct LittleEndian<'b>(pub(super) &'b [u8]);

impl<'b> LittleEndian<'b> {
    pub(super) fn bytes(&mut self, count: usize) -> Option<&'b [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(bytes)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }

    pub(super) fn u8(&mut self) -> Option<u8> {
        self.array().map(u8::from_le_bytes)
    }

    pub(super) fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub(super) fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub(super) fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
}

/// The extra fields of an entry: blocks with a number, a length and content
/// (APPNOTE, section 4.5.1).
#[derive(Clone, Copy)]
pub(super) struct Extra<'b>(pub(super) &'b [u8]);

pub(super) struct AesField {
    pub(super) version: u16,
    pub(super) vendor: [u8; 2],
    pub(super) strength: u8,
    pub(super) method: u16,
}

impl<'b> Extra<'b> {
    fn field(&self, wanted: u16) -> Option<LittleEndian<'b>> {
        let mut rest = LittleEndian(self.0);
        loop {
            let (id, length) = (rest.u16()?, rest.u16()?);
            let content = rest.bytes(length.into())?;
            if id == wanted {
                return Some(LittleEndian(content));
            }
        }
    }

    pub(super) fn zip64(&self) -> Option<LittleEndian<'b>> {
        self.field(ZIP64)
    }

    pub(super) fn aes(&self) -> Option<AesField> {
        let mut field = self.field(AES)?;
        Some(AesField {
            version: field.u16()?,
            vendor: field.array()?,
            strength: field.u8()?,
            method: field.u16()?,
        })
    }

    pub(super) fn unicode_path(&self, stored: &[u8]) -> Option<Vec<u8>> {
        let mut field = self.field(UNICODE_PATH)?;
        let (version, checksum) = (field.u8()?, field.u32()?);
        let is_for_this_name = version == 1 && checksum == Crc32::of(stored);
        let is_valid = is_for_this_name && std::str::from_utf8(field.0).is_ok();
        is_valid.then(|| field.0.to_vec())
    }

    pub(super) fn modified(&self) -> Option<SystemTime> {
        self.ntfs_time()
            .or_else(|| self.extended_time())
            .or_else(|| self.unix_time(OLD_INFO_ZIP_UNIX))
            .or_else(|| self.unix_time(PKWARE_UNIX))
    }

    fn ntfs_time(&self) -> Option<SystemTime> {
        let mut field = self.field(NTFS)?;
        let _reserved = field.u32()?;
        let ticks = Extra(field.0)
            .field(0x0001)?
            .u64()
            .filter(|&ticks| ticks != 0)?;
        let seconds = i64::try_from(ticks / NTFS_TICKS).ok()? - FROM_1601_TO_1970;
        since_1970(seconds, (ticks % NTFS_TICKS) as u32 * 100)
    }

    fn extended_time(&self) -> Option<SystemTime> {
        let mut field = self.field(EXTENDED_TIMESTAMP)?;
        let holds_it = field.u8()? & MODIFIED != 0;
        holds_it.then(|| unix_time(&mut field)).flatten()
    }

    fn unix_time(&self, id: u16) -> Option<SystemTime> {
        let mut field = self.field(id)?;
        let _accessed = field.u32()?;
        unix_time(&mut field)
    }
}

fn unix_time(field: &mut LittleEndian<'_>) -> Option<SystemTime> {
    since_1970((field.u32()? as i32).into(), 0)
}
