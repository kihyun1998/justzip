use std::time::SystemTime;

use crate::Error;
use crate::time::since_1970;

/// What the records of a pax extended header say (POSIX pax, "pax Extended
/// Header") about the entry after it.
#[derive(Debug, Default, Clone)]
pub(crate) struct Attributes {
    pub(crate) path: Option<Vec<u8>>,
    pub(crate) link_target: Option<Vec<u8>>,
    pub(crate) size: Option<u64>,
    pub(crate) modified: Option<Option<SystemTime>>,
    pub(crate) sparse: Option<Sparse>,
}

/// The `GNU.sparse.*` records (GNU tar's manual, "PAX Format, Versions 0.0
/// and 0.1" and "Version 1.0").
#[derive(Debug, Default, Clone)]
pub(crate) struct Sparse {
    pub(crate) version: (u64, u64),
    pub(crate) path: Option<Vec<u8>>,
    pub(crate) size: Option<u64>,
    pub(crate) map: Vec<u64>,
}

impl Attributes {
    pub(crate) fn apply(&mut self, mut records: &[u8]) -> Result<(), Error> {
        while !records.is_empty() {
            let (key, value, rest) = record(records).ok_or(malformed())?;
            self.set(key, value)?;
            records = rest;
        }
        Ok(())
    }

    fn set(&mut self, key: &[u8], value: &[u8]) -> Result<(), Error> {
        match key {
            b"path" => self.path = name(value)?,
            b"linkpath" => self.link_target = name(value)?,
            b"size" => self.size = optional(value)?,
            b"mtime" => self.modified = (!value.is_empty()).then(|| moment(value)),
            b"SUN.holesdata" => {
                return Err(Error::unsupported("a sparse file in the Solaris format"));
            }
            _ => {
                if let Some(key) = key.strip_prefix(b"GNU.sparse.") {
                    self.sparse.get_or_insert_default().set(key, value)?;
                }
            }
        }
        Ok(())
    }
}

impl Sparse {
    fn set(&mut self, key: &[u8], value: &[u8]) -> Result<(), Error> {
        match key {
            b"major" => self.version.0 = integer(value)?,
            b"minor" => self.version.1 = integer(value)?,
            b"name" => self.path = name(value)?,
            b"size" | b"realsize" => self.size = Some(integer(value)?),
            b"offset" if self.map.len() % 2 == 0 => self.map.push(integer(value)?),
            b"numbytes" if self.map.len() % 2 == 1 => self.map.push(integer(value)?),
            b"offset" | b"numbytes" => return Err(malformed()),
            b"map" if value.is_empty() => self.map.clear(),
            b"map" => {
                self.map = value
                    .split(|&byte| byte == b',')
                    .map(integer)
                    .collect::<Result<_, _>>()?;
            }
            _ => {}
        }
        Ok(())
    }
}

fn malformed() -> Error {
    Error::damaged("a pax extended header is malformed")
}

/// Splits `"%d %s=%s\n"`, whose number is the length of the whole record.
fn record(records: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let space = records.iter().position(|&byte| byte == b' ')?;
    let length = usize::try_from(integer(&records[..space]).ok()?).ok()?;
    let (record, rest) = records.split_at_checked(length)?;
    let (b'\n', record) = record.get(space + 1..)?.split_last()? else {
        return None;
    };
    let equals = record.iter().position(|&byte| byte == b'=')?;
    Some((&record[..equals], &record[equals + 1..], rest))
}

/// An empty value takes back what an earlier header said.
fn name(value: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    if value.contains(&0) {
        return Err(malformed());
    }
    Ok((!value.is_empty()).then(|| value.to_vec()))
}

fn optional(value: &[u8]) -> Result<Option<u64>, Error> {
    if value.is_empty() {
        Ok(None)
    } else {
        integer(value).map(Some)
    }
}

pub(crate) fn integer(digits: &[u8]) -> Result<u64, Error> {
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(malformed());
    }
    std::str::from_utf8(digits)
        .ok()
        .and_then(|digits| digits.parse().ok())
        .ok_or(malformed())
}

fn moment(value: &[u8]) -> Option<SystemTime> {
    let (negative, value) = match value.strip_prefix(b"-") {
        Some(rest) => (true, rest),
        None => (false, value),
    };
    let dot = value
        .iter()
        .position(|&byte| byte == b'.')
        .unwrap_or(value.len());
    let fraction = value.get(dot + 1..).unwrap_or_default();
    if !fraction.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let seconds = i64::try_from(integer(&value[..dot]).ok()?).ok()?;
    let nanoseconds = (0..9).fold(0, |nanoseconds, i| {
        nanoseconds * 10 + u32::from(fraction.get(i).map_or(0, |digit| digit - b'0'))
    });
    match (negative, nanoseconds) {
        (false, _) => since_1970(seconds, nanoseconds),
        (true, 0) => since_1970(-seconds, 0),
        (true, _) => since_1970(-seconds - 1, 1_000_000_000 - nanoseconds),
    }
}
