use std::io::{Read, Seek};

use super::extra::{Extra, LittleEndian};
use crate::Error;
use crate::stream::{ByteStream, Source};

const HEADER: &[u8] = b"PK\x01\x02";
const END: &[u8] = b"PK\x05\x06";
const ZIP64_END: &[u8] = b"PK\x06\x06";
const ZIP64_LOCATOR: &[u8] = b"PK\x06\x07";

const HEADER_LENGTH: usize = 46;
const END_LENGTH: usize = 22;
const ZIP64_END_LENGTH: usize = 56;
const ZIP64_LOCATOR_LENGTH: usize = 20;
const LONGEST_COMMENT: usize = 0xffff;

const PLAIN_ZIP64_END_SIZE: u64 = 44;

/// The version from which the directory itself can be encrypted (APPNOTE,
/// section 7.3.4).
const DIRECTORY_ENCRYPTION: u16 = 62;

/// A header of the central directory (APPNOTE, section 4.3.12).
pub(super) struct Record<'b> {
    pub(super) host: u8,
    pub(super) flags: u16,
    pub(super) method: u16,
    pub(super) time: u16,
    pub(super) date: u16,
    pub(super) checksum: u32,
    pub(super) stored: u64,
    pub(super) size: Size,
    pub(super) header: u64,
    pub(super) attributes: u32,
    pub(super) name: &'b [u8],
    pub(super) extra: Extra<'b>,
}

#[derive(Clone, Copy)]
pub(super) enum Size {
    Whole(u64),
    /// Some programs keep only the low 32 bits of a larger size.
    Low(u32),
}

impl Size {
    pub(super) fn matches(self, size: u64) -> bool {
        match self {
            Self::Whole(whole) => whole == size,
            Self::Low(low) => low == size as u32,
        }
    }
}

struct End {
    disks: [u32; 2],
    count: u64,
    count_mask: u64,
    size: u64,
    offset: u64,
    directory_end: u64,
}

pub(super) fn read<R: Read + Seek>(
    source: &mut Source<'_, R>,
    mut each: impl FnMut(Record<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    let end = find_end(source)?;
    if end.disks != [0, 0] {
        return Err(Error::unsupported("a zip split over several files"));
    }
    let mut moved_by = (end.directory_end.checked_sub(end.size))
        .and_then(|start| start.checked_sub(end.offset))
        .ok_or_else(does_not_fit)?;
    if moved_by > 0 && read_up_to(source, end.offset, HEADER.len())? == HEADER {
        moved_by = 0;
    }

    source.seek_to(end.offset + moved_by)?;
    let mut count: u64 = 0;
    let mut header = [0; HEADER_LENGTH];
    let mut variable = Vec::new();
    while source.read_full(&mut header)? == HEADER_LENGTH && header.starts_with(HEADER) {
        let (mut record, lengths) =
            parse_header(&header[HEADER.len()..]).ok_or_else(does_not_fit)?;
        variable.resize(lengths.iter().sum(), 0);
        if source.read_full(&mut variable)? < variable.len() {
            return Err(does_not_fit());
        }
        let (name, rest) = variable.split_at(lengths[0]);
        record.name = name;
        record.extra = Extra(&rest[..lengths[1]]);
        record.read_zip64()?;
        record.header = (record.header.checked_add(moved_by)).ok_or_else(does_not_fit)?;
        each(record)?;
        source.show_progress()?;
        count += 1;
    }
    if count & end.count_mask != end.count {
        return Err(Error::damaged(
            "the directory of the zip has not as many entries as recorded",
        ));
    }
    Ok(())
}

fn does_not_fit() -> Error {
    Error::damaged("the directory of the zip does not fit the archive")
}

fn read_up_to<R: Read + Seek>(
    source: &mut Source<'_, R>,
    offset: u64,
    count: usize,
) -> Result<Vec<u8>, Error> {
    if offset > source.length() {
        return Ok(Vec::new());
    }
    source.seek_to(offset)?;
    let mut bytes = vec![0; count];
    let read = source.read_full(&mut bytes)?;
    bytes.truncate(read);
    Ok(bytes)
}

fn find_end<R: Read + Seek>(source: &mut Source<'_, R>) -> Result<End, Error> {
    let longest = (END_LENGTH + LONGEST_COMMENT) as u64;
    let tail_start = source.length().saturating_sub(longest);
    let tail = read_up_to(source, tail_start, END_LENGTH + LONGEST_COMMENT)?;
    let (index, mut end) = (0..tail.len())
        .rev()
        .find_map(|index| Some((index, parse_end(&tail[index..])?)))
        .ok_or_else(|| Error::damaged("the archive is not a zip, or its end is missing"))?;
    end.directory_end = tail_start + index as u64;

    Ok(find_zip64_end(source, end.directory_end)?.unwrap_or(end))
}

/// APPNOTE, section 4.3.16.
fn parse_end(bytes: &[u8]) -> Option<End> {
    let mut fields = LittleEndian(bytes.strip_prefix(END)?);
    let disks = [fields.u16()?.into(), fields.u16()?.into()];
    let _count_on_this_disk = fields.u16()?;
    let end = End {
        disks,
        count: fields.u16()?.into(),
        count_mask: 0xffff,
        size: fields.u32()?.into(),
        offset: fields.u32()?.into(),
        directory_end: 0,
    };
    let comment = fields.u16()?;
    fields.bytes(comment.into()).map(|_| end)
}

fn find_zip64_end<R: Read + Seek>(
    source: &mut Source<'_, R>,
    end: u64,
) -> Result<Option<End>, Error> {
    let Some(locator_at) = end.checked_sub(ZIP64_LOCATOR_LENGTH as u64) else {
        return Ok(None);
    };
    let locator = read_up_to(source, locator_at, ZIP64_LOCATOR_LENGTH)?;
    let Some(recorded) = parse_zip64_locator(&locator) else {
        return Ok(None);
    };
    let before_locator = locator_at.saturating_sub(ZIP64_END_LENGTH as u64);
    for at in [recorded, before_locator] {
        let record = read_up_to(source, at, ZIP64_END_LENGTH)?;
        if let Some((mut end, is_directory_hidden)) = parse_zip64_end(&record) {
            if is_directory_hidden {
                return Err(Error::unsupported("a zip whose directory is encrypted"));
            }
            end.directory_end = at;
            return Ok(Some(end));
        }
    }
    Err(does_not_fit())
}

/// APPNOTE, section 4.3.15.
fn parse_zip64_locator(bytes: &[u8]) -> Option<u64> {
    let mut fields = LittleEndian(bytes.strip_prefix(ZIP64_LOCATOR)?);
    let _disk = fields.u32()?;
    fields.u64()
}

/// APPNOTE, section 4.3.14.
fn parse_zip64_end(bytes: &[u8]) -> Option<(End, bool)> {
    let mut fields = LittleEndian(bytes.strip_prefix(ZIP64_END)?);
    let size = fields.u64()?;
    let _version_made_by = fields.u16()?;
    let version_needed = fields.u16()?;
    let disks = [fields.u32()?, fields.u32()?];
    let _count_on_this_disk = fields.u64()?;
    let end = End {
        disks,
        count: fields.u64()?,
        count_mask: u64::MAX,
        size: fields.u64()?,
        offset: fields.u64()?,
        directory_end: 0,
    };
    let is_directory_hidden = version_needed >= DIRECTORY_ENCRYPTION && size > PLAIN_ZIP64_END_SIZE;
    Some((end, is_directory_hidden))
}

fn parse_header<'b>(bytes: &[u8]) -> Option<(Record<'b>, [usize; 3])> {
    let mut fields = LittleEndian(bytes);
    let _version = fields.u8()?;
    let host = fields.u8()?;
    let _version_needed = fields.u16()?;
    let (flags, method) = (fields.u16()?, fields.u16()?);
    let (time, date) = (fields.u16()?, fields.u16()?);
    let checksum = fields.u32()?;
    let (stored, size) = (fields.u32()?, fields.u32()?);
    let lengths = [fields.u16()?, fields.u16()?, fields.u16()?].map(usize::from);
    let (_disk, _internal_attributes) = (fields.u16()?, fields.u16()?);
    let record = Record {
        host,
        flags,
        method,
        time,
        date,
        checksum,
        stored: stored.into(),
        size: Size::Low(size),
        attributes: fields.u32()?,
        header: fields.u32()?.into(),
        name: &[],
        extra: Extra(&[]),
    };
    Some((record, lengths))
}

impl Record<'_> {
    /// Takes the numbers that do not fit the header from the zip64 field, which
    /// holds only those (APPNOTE, section 4.5.3).
    fn read_zip64(&mut self) -> Result<(), Error> {
        let Some(mut field) = self.extra.zip64() else {
            return Ok(());
        };
        let mut next = || {
            (field.u64()).ok_or_else(|| Error::damaged("the zip64 field of an entry is too short"))
        };
        if matches!(self.size, Size::Low(u32::MAX)) {
            self.size = Size::Whole(next()?);
        }
        for number in [&mut self.stored, &mut self.header] {
            if *number == u32::MAX.into() {
                *number = next()?;
            }
        }
        Ok(())
    }
}
