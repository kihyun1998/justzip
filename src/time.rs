use std::time::{Duration, SystemTime};

use crate::options::ReadLocalTime;

/// The date and time an entry of a zip has where the zip does not say in which
/// time zone, as [`Options::read_local_times`](crate::Options::read_local_times)
/// hands it to the app.
///
/// It is a date of the calendar between 1980 and 2107, with an even number of
/// seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    as_utc: SystemTime,
}

impl LocalTime {
    fn from_ms_dos(date: u16, time: u16) -> Option<Self> {
        let is_leap = |year: u16| year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let year = 1980 + (date >> 9);
        let [month, day] = [date >> 5 & 0xf, date & 0x1f].map(|field| field as u8);
        let [hour, minute, second] =
            [time >> 11, time >> 5 & 0x3f, (time & 0x1f) * 2].map(|field| field as u8);

        let february = if is_leap(year) { 29 } else { 28 };
        let months = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let months_before = usize::from(month).checked_sub(1)?;
        let days_in_month = *months.get(months_before)?;
        if !(1..=days_in_month).contains(&day) || hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        let years: i64 = (1970..year)
            .map(|year| if is_leap(year) { 366 } else { 365 })
            .sum();
        let months: i64 = months[..months_before].iter().copied().map(i64::from).sum();
        let days = years + months + i64::from(day) - 1;
        let [hours, minutes, seconds] = [hour, minute, second].map(i64::from);
        let as_utc = since_1970(((days * 24 + hours) * 60 + minutes) * 60 + seconds, 0)?;
        Some(Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
            as_utc,
        })
    }

    /// The year, from 1980 to 2107.
    pub fn year(&self) -> u16 {
        self.year
    }

    /// The month, from 1 to 12.
    pub fn month(&self) -> u8 {
        self.month
    }

    /// The day of the month, from 1.
    pub fn day(&self) -> u8 {
        self.day
    }

    /// The hour, from 0 to 23.
    pub fn hour(&self) -> u8 {
        self.hour
    }

    /// The minute, from 0 to 59.
    pub fn minute(&self) -> u8 {
        self.minute
    }

    /// The second, from 0 to 58.
    pub fn second(&self) -> u8 {
        self.second
    }

    /// The moment at which clocks set to UTC showed this. Where the zone of the
    /// zip was nine hours ahead of UTC, the time meant is nine hours before it.
    pub fn as_utc(&self) -> SystemTime {
        self.as_utc
    }
}

pub(crate) struct LocalTimes<'a> {
    read: Option<ReadLocalTime<'a>>,
}

impl<'a> LocalTimes<'a> {
    pub(crate) fn new(read: Option<ReadLocalTime<'a>>) -> Self {
        Self { read }
    }

    pub(crate) fn ms_dos(&mut self, date: u16, time: u16) -> Option<SystemTime> {
        let time = LocalTime::from_ms_dos(date, time)?;
        let read = self.read.as_mut().and_then(|read| read(time));
        Some(read.unwrap_or(time.as_utc))
    }
}

pub(crate) fn since_1970(seconds: i64, nanoseconds: u32) -> Option<SystemTime> {
    let distance = Duration::from_secs(seconds.unsigned_abs());
    let whole = if seconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(distance)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(distance)
    };
    whole?.checked_add(Duration::from_nanos(nanoseconds.into()))
}
