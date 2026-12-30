use std::time::{Duration, SystemTime};

pub(crate) fn since_1970(seconds: i64, nanoseconds: u32) -> Option<SystemTime> {
    let distance = Duration::from_secs(seconds.unsigned_abs());
    let whole = if seconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(distance)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(distance)
    };
    whole?.checked_add(Duration::from_nanos(nanoseconds.into()))
}

pub(crate) fn ms_dos_time_as_utc(date: u16, time: u16) -> Option<SystemTime> {
    let is_leap = |year: u16| year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let year = 1980 + (date >> 9);
    let (month, day) = (usize::from(date >> 5 & 0xf), i64::from(date & 0x1f));
    let (hour, minute, second) = (time >> 11, time >> 5 & 0x3f, (time & 0x1f) * 2);

    let february = if is_leap(year) { 29 } else { 28 };
    let months = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let days_in_month = *months.get(month.checked_sub(1)?)?;
    if !(1..=days_in_month).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let years: i64 = (1970..year)
        .map(|year| if is_leap(year) { 366 } else { 365 })
        .sum();
    let days = years + months[..month - 1].iter().sum::<i64>() + day - 1;
    let [hour, minute, second] = [hour, minute, second].map(i64::from);
    since_1970(((days * 24 + hour) * 60 + minute) * 60 + second, 0)
}
