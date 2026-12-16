use std::fmt;
use std::str::FromStr;

use itocore::InvalidInput;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Time {
    hour: u8,
    minute: u8,
    second: u8,
    nanosecond: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Offset {
    Z,

    Minutes(i16),
}

impl Offset {
    pub const MAX_MINUTES: i16 = 23 * 60 + 59;

    pub fn minutes(minutes: i16) -> Result<Offset, InvalidInput> {
        let o = Offset::Minutes(minutes);
        o.check()?;
        Ok(o)
    }

    fn check(self) -> Result<(), InvalidInput> {
        match self {
            Offset::Minutes(m) if m.unsigned_abs() > Self::MAX_MINUTES as u16 => Err(invalid(
                format!("the offset of {m} minutes is beyond ±23:59"),
            )),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DatetimeKind {
    OffsetDateTime,

    LocalDateTime,

    LocalDate,

    LocalTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Datetime {
    date: Option<Date>,
    time: Option<Time>,
    offset: Option<Offset>,
}

fn invalid(reason: String) -> InvalidInput {
    InvalidInput::value(reason)
}

impl Date {
    pub fn new(year: u16, month: u8, day: u8) -> Result<Date, InvalidInput> {
        if year > 9999 {
            return Err(invalid(format!("the year {year} is beyond 9999")));
        }
        if !(1..=12).contains(&month) {
            return Err(invalid(format!("the month {month} is not 1 to 12")));
        }
        let dim = days_in_month(year.into(), month.into());
        if day < 1 || u32::from(day) > dim {
            return Err(invalid(format!(
                "the day {day} is not in {year:04}-{month:02}, which has {dim} days"
            )));
        }
        Ok(Date { year, month, day })
    }

    pub fn year(&self) -> u16 {
        self.year
    }

    pub fn month(&self) -> u8 {
        self.month
    }

    pub fn day(&self) -> u8 {
        self.day
    }
}

impl Time {
    pub fn new(hour: u8, minute: u8, second: u8, nanosecond: u32) -> Result<Time, InvalidInput> {
        if hour > 23 {
            return Err(invalid(format!("the hour {hour} is beyond 23")));
        }
        if minute > 59 {
            return Err(invalid(format!("the minute {minute} is beyond 59")));
        }
        if second > 60 {
            return Err(invalid(format!("the second {second} is beyond 60")));
        }
        if nanosecond >= 1_000_000_000 {
            return Err(invalid(format!(
                "the fraction of {nanosecond} nanoseconds is a second or more"
            )));
        }
        Ok(Time {
            hour,
            minute,
            second,
            nanosecond,
        })
    }

    pub fn hour(&self) -> u8 {
        self.hour
    }

    pub fn minute(&self) -> u8 {
        self.minute
    }

    pub fn second(&self) -> u8 {
        self.second
    }

    pub fn nanosecond(&self) -> u32 {
        self.nanosecond
    }
}

impl Datetime {
    pub fn new(
        date: Option<Date>,
        time: Option<Time>,
        offset: Option<Offset>,
    ) -> Result<Datetime, InvalidInput> {
        if date.is_none() && time.is_none() {
            return Err(invalid("a date-time needs a date, a time or both".into()));
        }
        if let Some(o) = offset {
            if date.is_none() || time.is_none() {
                return Err(invalid(
                    "a date-time with an offset needs both a date and a time".into(),
                ));
            }
            o.check()?;
        }
        Ok(Datetime { date, time, offset })
    }

    pub fn date(&self) -> Option<Date> {
        self.date
    }

    pub fn time(&self) -> Option<Time> {
        self.time
    }

    pub fn offset(&self) -> Option<Offset> {
        self.offset
    }

    pub fn kind(&self) -> DatetimeKind {
        match (
            self.date.is_some(),
            self.time.is_some(),
            self.offset.is_some(),
        ) {
            (true, true, true) => DatetimeKind::OffsetDateTime,
            (true, true, false) => DatetimeKind::LocalDateTime,
            (true, false, _) => DatetimeKind::LocalDate,
            _ => DatetimeKind::LocalTime,
        }
    }
}

impl From<Date> for Datetime {
    fn from(date: Date) -> Self {
        Datetime {
            date: Some(date),
            time: None,
            offset: None,
        }
    }
}

impl From<Time> for Datetime {
    fn from(time: Time) -> Self {
        Datetime {
            date: None,
            time: Some(time),
            offset: None,
        }
    }
}

impl fmt::Display for Datetime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(d) = &self.date {
            write!(f, "{:04}-{:02}-{:02}", d.year, d.month, d.day)?;
            if self.time.is_some() {
                f.write_str("T")?;
            }
        }
        if let Some(t) = &self.time {
            write!(f, "{:02}:{:02}:{:02}", t.hour, t.minute, t.second)?;
            if t.nanosecond != 0 {
                let frac = format!("{:09}", t.nanosecond);
                write!(f, ".{}", frac.trim_end_matches('0'))?;
            }
        }
        match self.offset {
            Some(Offset::Z) => f.write_str("Z")?,
            Some(Offset::Minutes(m)) => {
                let sign = if m < 0 { '-' } else { '+' };

                let a = m.unsigned_abs();
                write!(f, "{sign}{:02}:{:02}", a / 60, a % 60)?;
            }
            None => {}
        }
        Ok(())
    }
}

fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn num(b: &[u8]) -> Option<u32> {
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(b.iter().fold(0, |a, d| a * 10 + (d - b'0') as u32))
}

fn is_leap(y: u32) -> bool {
    (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400)
}

fn parse_date(b: &[u8]) -> Result<Date, &'static str> {
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return Err("invalid date");
    }
    let (Some(y), Some(m), Some(d)) = (num(&b[0..4]), num(&b[5..7]), num(&b[8..10])) else {
        return Err("invalid date");
    };
    if !(1..=12).contains(&m) {
        return Err("month out of range");
    }
    let dim = days_in_month(y, m);
    if d < 1 || d > dim {
        return Err("day out of range");
    }
    Ok(Date {
        year: y as u16,
        month: m as u8,
        day: d as u8,
    })
}

fn parse_time(b: &[u8]) -> Result<(Time, usize), &'static str> {
    if b.len() < 5 || b[2] != b':' {
        return Err("invalid time");
    }
    let (Some(h), Some(m)) = (num(&b[0..2]), num(&b[3..5])) else {
        return Err("invalid time");
    };
    if h > 23 {
        return Err("hour out of range");
    }
    if m > 59 {
        return Err("minute out of range");
    }
    let mut used = 5;
    let (mut s, mut ns) = (0, 0u32);
    if b.get(5) == Some(&b':') {
        let Some(sec) = b.get(6..8).and_then(num) else {
            return Err("invalid seconds");
        };
        if sec > 60 {
            return Err("second out of range");
        }
        s = sec;
        used = 8;
        if b.get(8) == Some(&b'.') {
            let end = b[9..]
                .iter()
                .position(|c| !c.is_ascii_digit())
                .map_or(b.len(), |i| 9 + i);
            if end == 9 {
                return Err("a fraction needs digits");
            }
            let mut v = 0u32;
            for i in 0..9 {
                v = v * 10
                    + b.get(9 + i)
                        .filter(|_| 9 + i < end)
                        .map_or(0, |d| (d - b'0') as u32);
            }
            ns = v;
            used = end;
        }
    }
    Ok((
        Time {
            hour: h as u8,
            minute: m as u8,
            second: s as u8,
            nanosecond: ns,
        },
        used,
    ))
}

pub(crate) fn parse_datetime(t: &str) -> Result<Datetime, &'static str> {
    let b = t.as_bytes();
    if b.len() >= 5 && b[2] == b':' {
        let (time, used) = parse_time(b)?;
        if used != b.len() {
            return Err("invalid time");
        }
        return Ok(Datetime {
            date: None,
            time: Some(time),
            offset: None,
        });
    }
    if b.len() < 10 {
        return Err("invalid date-time");
    }
    let date = parse_date(&b[..10])?;
    if b.len() == 10 {
        return Ok(Datetime {
            date: Some(date),
            time: None,
            offset: None,
        });
    }
    if !matches!(b[10], b'T' | b't' | b' ') {
        return Err("expected T between date and time");
    }
    let (time, used) = parse_time(&b[11..])?;
    let rest = &b[11 + used..];
    let offset = match rest {
        [] => None,
        [b'Z' | b'z'] => Some(Offset::Z),
        [sign @ (b'+' | b'-'), r @ ..] if r.len() == 5 && r[2] == b':' => {
            let (Some(h), Some(m)) = (num(&r[0..2]), num(&r[3..5])) else {
                return Err("invalid offset");
            };
            if h > 23 || m > 59 {
                return Err("offset out of range");
            }
            let mins = (h * 60 + m) as i16;
            Some(Offset::Minutes(if *sign == b'-' { -mins } else { mins }))
        }
        _ => return Err("invalid offset"),
    };
    Ok(Datetime {
        date: Some(date),
        time: Some(time),
        offset,
    })
}

impl FromStr for Datetime {
    type Err = crate::error::ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse_datetime(s).map_err(|m| crate::error::ParseError::new(0, format!("{m} in {s:?}")))
    }
}
