use std::time::{Duration, SystemTime};

use crate::Error;

pub(crate) const BLOCK: usize = 512;

pub(crate) type Block = [u8; BLOCK];

/// A tar header block (POSIX pax, "ustar Interchange Format", and GNU tar's
/// `src/tar.h`).
pub(crate) struct Header<'b>(&'b Block);

pub(crate) struct SparseFields<'b> {
    pub(crate) extents: &'b [u8],
    pub(crate) has_more: bool,
    pub(crate) size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavor {
    /// No `ustar` mark: the format from before POSIX.
    Old,
    Ustar,
    Gnu,
    /// The `star` program's variant of ustar.
    Star,
}

impl<'b> Header<'b> {
    pub(crate) fn parse(block: &'b Block) -> Option<Self> {
        let recorded = number(&block[148..156])?;
        let (mut unsigned, mut signed) = (0i64, 0i64);
        for (i, &byte) in block.iter().enumerate() {
            let byte = if (148..156).contains(&i) { b' ' } else { byte };
            unsigned += i64::from(byte);
            signed += i64::from(byte as i8);
        }
        (recorded == unsigned || recorded == signed).then_some(Self(block))
    }

    pub(crate) fn flavor(&self) -> Flavor {
        match &self.0[257..265] {
            b"ustar  \0" => Flavor::Gnu,
            [b'u', b's', b't', b'a', b'r', ..] if &self.0[508..] == b"tar\0" => Flavor::Star,
            [b'u', b's', b't', b'a', b'r', ..] => Flavor::Ustar,
            _ => Flavor::Old,
        }
    }

    pub(crate) fn kind(&self) -> u8 {
        self.0[156]
    }

    pub(crate) fn path(&self) -> Vec<u8> {
        let name = text(&self.0[..100]);
        let prefix = match self.flavor() {
            Flavor::Ustar => text(&self.0[345..500]),
            Flavor::Star => text(&self.0[345..476]),
            Flavor::Gnu | Flavor::Old => b"",
        };
        if prefix.is_empty() {
            name.to_vec()
        } else {
            [prefix, b"/", name].concat()
        }
    }

    pub(crate) fn link_target(&self) -> Vec<u8> {
        text(&self.0[157..257]).to_vec()
    }

    pub(crate) fn size(&self) -> Result<u64, Error> {
        size(&self.0[124..136])
    }

    pub(crate) fn mode(&self) -> Option<u32> {
        u32::try_from(number(&self.0[100..108])?).ok()
    }

    pub(crate) fn modified(&self) -> Option<SystemTime> {
        time(number(&self.0[136..148])?, 0)
    }

    pub(crate) fn sparse(&self) -> Result<SparseFields<'b>, Error> {
        Ok(SparseFields {
            extents: &self.0[386..482],
            has_more: self.0[482] != 0,
            size: size(&self.0[483..495])?,
        })
    }
}

pub(crate) fn text(field: &[u8]) -> &[u8] {
    let end = field
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(field.len());
    &field[..end]
}

pub(crate) fn size(field: &[u8]) -> Result<u64, Error> {
    number(field)
        .and_then(|value| u64::try_from(value).ok())
        .ok_or(Error::damaged(
            "a tar header holds a size that is not a number",
        ))
}

/// A numeric field: octal digits, or GNU's base-256 where the first bit is set.
fn number(field: &[u8]) -> Option<i64> {
    if field[0] & 0x80 != 0 {
        let negative = field[0] & 0x40 != 0;
        let mut value = if negative { -1i64 } else { 0 };
        for (i, &byte) in field.iter().enumerate() {
            let byte = if i == 0 && !negative {
                byte & 0x7f
            } else {
                byte
            };
            value = value.checked_mul(256)? | i64::from(byte);
        }
        return Some(value);
    }
    let digits = field.trim_ascii_start();
    let start = digits
        .iter()
        .position(|&byte| byte != 0)
        .unwrap_or(digits.len());
    let digits = &digits[start..];
    let end = digits
        .iter()
        .position(|byte| matches!(byte, 0 | b' '))
        .unwrap_or(digits.len());
    digits[..end]
        .iter()
        .try_fold(0i64, |value, &digit| match digit {
            b'0'..=b'7' => value.checked_mul(8)?.checked_add(i64::from(digit - b'0')),
            _ => None,
        })
}

pub(crate) fn time(seconds: i64, nanoseconds: u32) -> Option<SystemTime> {
    let distance = Duration::from_secs(seconds.unsigned_abs());
    let whole = if seconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(distance)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(distance)
    };
    whole?.checked_add(Duration::from_nanos(nanoseconds.into()))
}
