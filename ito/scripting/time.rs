use crate::scripting::args::LuaExt;
use jiff::civil::DateTime;
use jiff::fmt::rfc2822;
use jiff::fmt::strtime;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use mlua::{Lua, Result as LuaResult, Table, Value};

enum TimeArg {
    Unix(f64),
    Text(String),
}

impl TimeArg {
    fn from_value(value: &Value, what: &str) -> LuaResult<Self> {
        match value {
            Value::Integer(n) => Ok(TimeArg::Unix(*n as f64)),
            Value::Number(n) => {
                if !n.is_finite() {
                    return Err(mlua::Error::runtime(format!(
                        "{what} expects a finite Unix timestamp, got {n}"
                    )));
                }
                Ok(TimeArg::Unix(*n))
            }
            Value::String(s) => Ok(TimeArg::Text(s.to_str()?.trim().to_string())),
            other => Err(mlua::Error::runtime(format!(
                "{what} expects a timestamp -- Unix seconds as a number, or a \
                 string like \"2026-08-10T12:00:00Z\" -- got {}",
                other.type_name()
            ))),
        }
    }

    #[allow(clippy::wrong_self_convention)]
    fn to_secs_zoned(self, what: &str) -> LuaResult<f64> {
        match self {
            TimeArg::Unix(secs) => Ok(secs),

            TimeArg::Text(text) => text
                .parse::<Timestamp>()
                .or_else(|e| {
                    rfc2822::DateTimeParser::new()
                        .parse_timestamp(&text)
                        .map_err(|_| e)
                })
                .map(timestamp_to_secs)
                .map_err(|e| {
                    mlua::Error::runtime(format!(
                        "{what} could not read '{text}' as a timestamp with its own \
                         offset ({e}); expected RFC 3339 like \"2026-08-10T12:00:00Z\" \
                         or RFC 2822"
                    ))
                }),
        }
    }
}

fn parse_civil(text: &str, zone: &TimeZone, what: &str) -> LuaResult<f64> {
    if text.parse::<Timestamp>().is_ok() {
        return Err(mlua::Error::runtime(format!(
            "{what} expects '{text}' to carry no UTC offset -- it already has one. \
             Use time.parse_rfc3339 to read a timestamp that names its own zone."
        )));
    }
    let dt = text
        .parse::<DateTime>()
        .or_else(|_| text.parse::<jiff::civil::Date>().map(|d| d.at(0, 0, 0, 0)))
        .map_err(|_| {
            mlua::Error::runtime(format!(
                "{what} could not read '{text}' as a date or date-time; expected \
                 something like \"2026-08-10T12:00:00\" or \"2026-08-10\""
            ))
        })?;
    let zoned = zone
        .to_ambiguous_zoned_datetime(dt)
        .compatible()
        .map_err(|e| mlua::Error::runtime(format!("{what} could not place '{text}': {e}")))?;
    Ok(timestamp_to_secs(zoned.timestamp()))
}

fn timestamp_to_secs(ts: Timestamp) -> f64 {
    ts.as_second() as f64 + f64::from(ts.subsec_nanosecond()) / 1e9
}

fn secs_to_timestamp(secs: f64, what: &str) -> LuaResult<Timestamp> {
    let mut whole = secs.trunc() as i64;
    let mut nanos = ((secs - secs.trunc()) * 1e9).round() as i32;

    if nanos.abs() >= 1_000_000_000 {
        let carry = i64::from(nanos.signum());
        whole += carry;
        nanos -= (carry * 1_000_000_000) as i32;
    }
    Timestamp::new(whole, nanos)
        .map_err(|e| mlua::Error::runtime(format!("{what}: {secs} is not a valid timestamp ({e})")))
}

pub(crate) fn parse_delta_value(value: &Value, what: &str) -> LuaResult<f64> {
    match value {
        Value::Integer(n) => Ok(*n as f64),
        Value::Number(n) => {
            if !n.is_finite() {
                return Err(mlua::Error::runtime(format!(
                    "{what} expects a finite number of seconds, got {n}"
                )));
            }
            Ok(*n)
        }
        Value::String(s) => {
            let text = s.to_str()?;
            parse_delta_str(text.trim(), what)
        }
        other => Err(mlua::Error::runtime(format!(
            "{what} expects a delta -- seconds as a number, or a string like \
             \"30s\", \"1h 30min\" or \"4d2h\" -- got {}",
            other.type_name()
        ))),
    }
}

const CALENDAR_UNITS: &[(&str, &str, i64)] = &[
    ("M", "month", 1),
    ("month", "month", 1),
    ("months", "month", 1),
    ("y", "year", 12),
    ("year", "year", 12),
    ("years", "year", 12),
    ("yr", "year", 12),
    ("yrs", "year", 12),
];

fn calendar_unit_of(word: &str) -> Option<(&'static str, i64)> {
    CALENDAR_UNITS
        .iter()
        .find(|(spelling, _, _)| *spelling == word)
        .map(|&(_, kind, months)| (kind, months))
}

fn calendar_unit(text: &str) -> Option<&'static str> {
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_alphabetic()) {
        let tail = &rest[start..];
        let end = tail
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(tail.len());
        let (word, next) = tail.split_at(end);
        if let Some((kind, _)) = calendar_unit_of(word) {
            return Some(kind);
        }
        rest = next;
    }
    None
}

fn split_calendar(text: &str) -> (i64, String) {
    let mut months = 0i64;
    let mut rest = Vec::new();
    let mut chars = text.trim().chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let mut num = String::new();
        while let Some(c) = chars.next_if(|c| c.is_ascii_digit() || *c == '.') {
            num.push(c);
        }
        let mut unit = String::new();
        while let Some(c) = chars.next_if(|c| c.is_ascii_alphabetic()) {
            unit.push(c);
        }
        if num.is_empty() && unit.is_empty() {
            return if chars.peek().is_none() {
                (months, rest.join(" "))
            } else {
                (0, text.trim().to_string())
            };
        }
        let Some((_, per)) = calendar_unit_of(&unit) else {
            rest.push(format!("{num}{unit}"));
            continue;
        };
        match num.parse::<i64>().ok().and_then(|n| n.checked_mul(per)) {
            Some(n) => months = months.saturating_add(n),

            None => return (0, text.trim().to_string()),
        }
    }
}

fn parse_delta_str(text: &str, what: &str) -> LuaResult<f64> {
    if let Some(unit) = calendar_unit(text) {
        return Err(mlua::Error::runtime(format!(
            "{what} cannot read '{text}': a {unit} has no fixed length in \
             seconds until it is anchored to a date. Use \
             time.add_utc(t, '{text}') / time.sub_utc(t, '{text}') (or the \
             _local/_tz variants), which anchor at the timestamp."
        )));
    }
    if text.starts_with('-') {
        return Err(mlua::Error::runtime(format!(
            "{what} cannot read '{text}': deltas are unsigned durations. Use \
             time.sub_utc(t, '{}') (or the _local/_tz variants) to go backwards.",
            text.trim_start_matches('-')
        )));
    }
    humantime::parse_duration(text)
        .map(|d| d.as_secs_f64())
        .map_err(|e| {
            if !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || c == '.') {
                let fix = if text.contains('.') {
                    format!("pass the number {text}")
                } else {
                    format!("write \"{text}s\" for seconds, or pass the number {text}")
                };
                return mlua::Error::runtime(format!("{what} needs a unit on '{text}' -- {fix}."));
            }
            mlua::Error::runtime(format!(
                "{what} could not read '{text}' as a delta ({e}); expected \
                 something like \"30s\", \"1h 30min\" or \"4d2h5m\""
            ))
        })
}

fn zone_from(text: &str, what: &str) -> LuaResult<TimeZone> {
    let text = text.trim();
    if text.starts_with('+') || text.starts_with('-') {
        return Err(mlua::Error::runtime(format!(
            "{what} expects an IANA time zone name like \"Europe/Berlin\", got the \
             fixed offset '{text}'."
        )));
    }
    TimeZone::get(text).map_err(|_| {
        mlua::Error::runtime(format!(
            "{what} does not know the time zone '{text}'; expected an IANA name \
             like \"Europe/Berlin\", \"America/New_York\" or \"UTC\""
        ))
    })
}

fn check_pattern(pattern: &str, what: &str) -> LuaResult<()> {
    if pattern.contains('%') {
        return Ok(());
    }
    let hint = if pattern.starts_with('+')
        || (pattern.starts_with('-') && pattern.len() > 1)
        || pattern.eq_ignore_ascii_case("z")
        || pattern.eq_ignore_ascii_case("utc")
        || pattern.contains('/')
    {
        " -- check the argument order"
    } else {
        ""
    };
    Err(mlua::Error::runtime(format!(
        "{what} takes a strftime pattern with at least one % conversion, \
         not '{pattern}'{hint}."
    )))
}

fn format_pattern(ts: Timestamp, zone: TimeZone, pattern: &str, what: &str) -> LuaResult<String> {
    check_pattern(pattern, what)?;
    let zoned = ts.to_zoned_datetime(zone);
    strtime::format(pattern, &zoned).map_err(|e| {
        mlua::Error::runtime(format!(
            "{what} could not format with '{pattern}': {e}; expected strftime \
             conversions like %Y-%m-%d or %H:%M:%S"
        ))
    })
}

fn format_rfc3339_in(ts: Timestamp, zone: TimeZone, what: &str) -> LuaResult<String> {
    let zoned = ts.to_zoned_datetime(zone);

    let text = strtime::format("%Y-%m-%dT%H:%M:%S%.f%:z", &zoned)
        .map_err(|e| mlua::Error::runtime(format!("{what} could not format: {e}")))?;
    Ok(match text.strip_suffix("+00:00") {
        Some(head) => format!("{head}Z"),
        None => text,
    })
}

fn format_civil_in(ts: Timestamp, zone: TimeZone, what: &str) -> LuaResult<String> {
    let zoned = ts.to_zoned_datetime(zone);
    strtime::format("%Y-%m-%dT%H:%M:%S%.f", &zoned)
        .map_err(|e| mlua::Error::runtime(format!("{what} could not format: {e}")))
}

fn format_delta(secs: f64) -> String {
    let secs = secs.trunc();
    let sign = if secs < 0.0 { "-" } else { "" };
    let mut rest = secs.abs() as u64;
    let mut parts = Vec::new();
    for (unit, label) in [(86_400, "d"), (3_600, "h"), (60, "m"), (1, "s")] {
        let n = rest / unit;
        if n > 0 {
            parts.push(format!("{n}{label}"));
            rest -= n * unit;
        }
    }

    if parts.is_empty() {
        return format!("{sign}0s");
    }
    format!("{sign}{}", parts.join(" "))
}

fn unit_seconds(name: &str, what: &str) -> LuaResult<f64> {
    match name.trim() {
        "s" | "sec" | "secs" | "second" | "seconds" => Ok(1.0),
        "m" | "min" | "mins" | "minute" | "minutes" => Ok(60.0),
        "h" | "hr" | "hrs" | "hour" | "hours" => Ok(3600.0),
        "d" | "day" | "days" => Ok(86_400.0),
        other => Err(mlua::Error::runtime(format!(
            "{what} does not know the unit '{other}'; expected one of \"s\", \
             \"m\", \"h\", \"d\"."
        ))),
    }
}

fn local_zone() -> TimeZone {
    TimeZone::system()
}

pub fn register(lua: &Lua) -> LuaResult<()> {
    let module = lua.create_table()?;

    module.set(
        "parse_rfc3339",
        lua.function("time.parse_rfc3339", |_, text: String| {
            let text = text.trim();
            let ts = text.parse::<Timestamp>().map_err(|e| {
                mlua::Error::runtime(format!(
                    "time.parse_rfc3339 could not read '{text}' ({e}); RFC 3339 \
                     requires a full date-time with a UTC offset, like \
                     \"2026-08-10T12:00:00Z\" or \"2026-08-10T14:00:00+02:00\""
                ))
            })?;
            Ok(timestamp_to_secs(ts))
        })?,
    )?;

    module.set(
        "parse_rfc2822",
        lua.function("time.parse_rfc2822", |_, text: String| {
            let text = text.trim();
            let ts = rfc2822::DateTimeParser::new()
                .parse_timestamp(text)
                .map_err(|e| {
                    mlua::Error::runtime(format!(
                        "time.parse_rfc2822 could not read '{text}' ({e}); RFC 2822 \
                         expects a date-time with a zone, like \
                         \"Thu, 29 Feb 2024 05:34:45 -0500\" or \
                         \"Sat, 13 Jul 2024 15:09:59 GMT\""
                    ))
                })?;
            Ok(timestamp_to_secs(ts))
        })?,
    )?;

    module.set(
        "parse_civil_utc",
        lua.function("time.parse_civil_utc", |_, text: String| {
            parse_civil(text.trim(), &TimeZone::UTC, "time.parse_civil_utc")
        })?,
    )?;

    module.set(
        "parse_civil_tz",
        lua.function(
            "time.parse_civil_tz",
            |_, (text, zone): (String, String)| {
                let zone = zone_from(&zone, "time.parse_civil_tz")?;
                parse_civil(text.trim(), &zone, "time.parse_civil_tz")
            },
        )?,
    )?;

    module.set(
        "parse_fmt_utc",
        lua.function(
            "time.parse_fmt_utc",
            |_, (text, pattern): (String, String)| {
                parse_fmt(text.trim(), &pattern, TimeZone::UTC, "time.parse_fmt_utc")
            },
        )?,
    )?;

    module.set(
        "parse_fmt_tz",
        lua.function(
            "time.parse_fmt_tz",
            |_, (text, pattern, zone): (String, String, String)| {
                let zone = zone_from(&zone, "time.parse_fmt_tz")?;
                parse_fmt(text.trim(), &pattern, zone, "time.parse_fmt_tz")
            },
        )?,
    )?;

    module.set(
        "format_rfc3339_utc",
        lua.function("time.format_rfc3339_utc", |_, t: Value| {
            let secs = TimeArg::from_value(&t, "time.format_rfc3339_utc")?
                .to_secs_zoned("time.format_rfc3339_utc")?;
            let ts = secs_to_timestamp(secs, "time.format_rfc3339_utc")?;
            format_rfc3339_in(ts, TimeZone::UTC, "time.format_rfc3339_utc")
        })?,
    )?;

    module.set(
        "format_rfc3339_tz",
        lua.function("time.format_rfc3339_tz", |_, (t, zone): (Value, String)| {
            let secs = TimeArg::from_value(&t, "time.format_rfc3339_tz")?
                .to_secs_zoned("time.format_rfc3339_tz")?;
            let ts = secs_to_timestamp(secs, "time.format_rfc3339_tz")?;
            let zone = zone_from(&zone, "time.format_rfc3339_tz")?;
            format_rfc3339_in(ts, zone, "time.format_rfc3339_tz")
        })?,
    )?;

    module.set(
        "format_rfc2822",
        lua.function("time.format_rfc2822", |_, t: Value| {
            let secs = TimeArg::from_value(&t, "time.format_rfc2822")?
                .to_secs_zoned("time.format_rfc2822")?;
            let ts = secs_to_timestamp(secs, "time.format_rfc2822")?;
            let mut out = String::new();
            rfc2822::DateTimePrinter::new()
                .print_timestamp(&ts, &mut out)
                .map_err(|e| {
                    mlua::Error::runtime(format!("time.format_rfc2822 could not format: {e}"))
                })?;
            Ok(out)
        })?,
    )?;

    module.set(
        "format_imf",
        lua.function("time.format_imf", |_, t: Value| {
            let secs =
                TimeArg::from_value(&t, "time.format_imf")?.to_secs_zoned("time.format_imf")?;
            let ts = secs_to_timestamp(secs, "time.format_imf")?;
            let mut out = String::new();
            rfc2822::DateTimePrinter::new()
                .print_timestamp_rfc9110(&ts, &mut out)
                .map_err(|e| {
                    mlua::Error::runtime(format!("time.format_imf could not format: {e}"))
                })?;
            Ok(out)
        })?,
    )?;

    module.set(
        "format_fmt_utc",
        lua.function("time.format_fmt_utc", |_, (t, pattern): (Value, String)| {
            let secs = TimeArg::from_value(&t, "time.format_fmt_utc")?
                .to_secs_zoned("time.format_fmt_utc")?;
            let ts = secs_to_timestamp(secs, "time.format_fmt_utc")?;
            format_pattern(ts, TimeZone::UTC, &pattern, "time.format_fmt_utc")
        })?,
    )?;

    module.set(
        "format_fmt_tz",
        lua.function(
            "time.format_fmt_tz",
            |_, (t, pattern, zone): (Value, String, String)| {
                let secs = TimeArg::from_value(&t, "time.format_fmt_tz")?
                    .to_secs_zoned("time.format_fmt_tz")?;
                let ts = secs_to_timestamp(secs, "time.format_fmt_tz")?;
                let zone = zone_from(&zone, "time.format_fmt_tz")?;
                format_pattern(ts, zone, &pattern, "time.format_fmt_tz")
            },
        )?,
    )?;

    module.set(
        "parse_delta",
        lua.function("time.parse_delta", |_, value: Value| {
            parse_delta_value(&value, "time.parse_delta")
        })?,
    )?;

    module.set(
        "format_delta",
        lua.function("time.format_delta", |_, value: Value| {
            Ok(format_delta(parse_delta_value(
                &value,
                "time.format_delta",
            )?))
        })?,
    )?;

    for (name, secs) in [("minutes", 60.0), ("hours", 3600.0), ("days", 86_400.0)] {
        module.set(
            name,
            lua.function(format!("time.{name}"), move |_, n: Value| {
                let what = format!("time.{name}");
                let n = match n {
                    Value::Integer(n) => n as f64,
                    Value::Number(n) if n.is_finite() => n,
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "{what} expects a finite number of {name}, got {}",
                            other.type_name()
                        )));
                    }
                };
                Ok(n * secs)
            })?,
        )?;
    }

    module.set(
        "truncate",
        lua.function("time.truncate", |_, (value, unit): (Value, String)| {
            let secs = parse_delta_value(&value, "time.truncate")?;
            let unit = unit_seconds(&unit, "time.truncate")?;
            Ok((secs / unit).trunc() * unit)
        })?,
    )?;

    module.set(
        "count",
        lua.function("time.count", |_, (value, unit): (Value, String)| {
            let secs = parse_delta_value(&value, "time.count")?;
            let unit = unit_seconds(&unit, "time.count")?;
            Ok((secs / unit).trunc())
        })?,
    )?;

    for (name, negate) in [("add_utc", false), ("sub_utc", true)] {
        let what = format!("time.{name}");
        module.set(
            name,
            lua.function(
                format!("time.{name}"),
                move |_, (t, delta): (Value, Value)| {
                    let secs = TimeArg::from_value(&t, &what)?.to_secs_zoned(&what)?;
                    shift(secs, &delta, TimeZone::UTC, negate, &what)
                },
            )?,
        )?;
    }

    module.set(
        "format_civil_utc",
        lua.function("time.format_civil_utc", |_, t: Value| {
            let what = "time.format_civil_utc";
            let secs = TimeArg::from_value(&t, what)?.to_secs_zoned(what)?;
            format_civil_in(secs_to_timestamp(secs, what)?, TimeZone::UTC, what)
        })?,
    )?;
    module.set(
        "format_civil_tz",
        lua.function("time.format_civil_tz", |_, (t, zone): (Value, String)| {
            let what = "time.format_civil_tz";
            let secs = TimeArg::from_value(&t, what)?.to_secs_zoned(what)?;
            let zone = zone_from(&zone, what)?;
            format_civil_in(secs_to_timestamp(secs, what)?, zone, what)
        })?,
    )?;

    for (name, negate) in [("add_tz", false), ("sub_tz", true)] {
        let what = format!("time.{name}");
        module.set(
            name,
            lua.function(
                format!("time.{name}"),
                move |_, (t, delta, zone): (Value, Value, String)| {
                    let secs = TimeArg::from_value(&t, &what)?.to_secs_zoned(&what)?;
                    let zone = zone_from(&zone, &what)?;
                    shift(secs, &delta, zone, negate, &what)
                },
            )?,
        )?;
    }

    lua.globals().set("time", module)?;
    Ok(())
}

fn parse_fmt(text: &str, pattern: &str, zone: TimeZone, what: &str) -> LuaResult<f64> {
    check_pattern(pattern, what)?;
    let parsed = strtime::parse(pattern, text).map_err(|e| {
        mlua::Error::runtime(format!(
            "{what} could not read '{text}' with '{pattern}': {e}"
        ))
    })?;
    if parsed.offset().is_some() {
        return Err(mlua::Error::runtime(format!(
            "{what} read an offset or zone from '{text}' with '{pattern}', which \
             would override the zone argument; drop %z/%Z/%Q from the pattern, or \
             read a self-zoned timestamp with time.parse_rfc3339."
        )));
    }
    let dt = parsed.to_datetime().or_else(|_| {
        parsed.to_date().map(|d| d.at(0, 0, 0, 0)).map_err(|e| {
            mlua::Error::runtime(format!(
                "{what} read '{text}' with '{pattern}', but it yields no date: {e}"
            ))
        })
    })?;
    let zoned = zone
        .to_ambiguous_zoned_datetime(dt)
        .compatible()
        .map_err(|e| mlua::Error::runtime(format!("{what} could not place '{text}': {e}")))?;
    Ok(timestamp_to_secs(zoned.timestamp()))
}

fn shift(secs: f64, delta: &Value, zone: TimeZone, negate: bool, what: &str) -> LuaResult<f64> {
    let (months, fixed) = match delta {
        Value::Integer(_) | Value::Number(_) => (0, parse_delta_value(delta, what)?),
        Value::String(s) => {
            let text = s.to_str()?;
            let text = text.trim();
            let (months, rest) = split_calendar(text);
            if months == 0 && rest == text && calendar_unit(text).is_some() {
                return Err(mlua::Error::runtime(format!(
                    "{what} cannot read '{text}': months and years take a whole, \
                     unsigned count (`2M`, `1y`); use sub_* to go backwards"
                )));
            }
            let fixed = if months == 0 || !rest.is_empty() {
                parse_delta_str(&rest_or(text, months, &rest), what)?
            } else {
                0.0
            };
            (months, fixed)
        }
        other => {
            return Err(mlua::Error::runtime(format!(
                "{what} expects a delta -- seconds as a number, or a string like \
                 \"30s\", \"1h 30min\" or \"1M\" -- got {}",
                other.type_name()
            )));
        }
    };
    let sign = if negate { -1.0 } else { 1.0 };
    let mut out = secs;
    if months != 0 {
        let span = Span::new()
            .try_months(if negate { -months } else { months })
            .map_err(|e| mlua::Error::runtime(format!("{what}: {months} months: {e}")))?;
        let zoned = secs_to_timestamp(secs, what)?.to_zoned_datetime(zone);
        let shifted = zoned
            .checked_add(span)
            .map_err(|e| mlua::Error::runtime(format!("{what} could not shift: {e}")))?;
        out = timestamp_to_secs(shifted.timestamp());
    }
    let out = out + sign * fixed;

    secs_to_timestamp(out, what)?;
    Ok(out)
}

fn rest_or(text: &str, months: i64, rest: &str) -> String {
    if months == 0 {
        text.to_string()
    } else {
        rest.to_string()
    }
}

pub fn register_host_time(lua: &Lua) -> LuaResult<()> {
    let module: Table = lua.globals().get("time")?;

    module.set(
        "now",
        lua.function("time.now", |_, ()| Ok(timestamp_to_secs(Timestamp::now())))?,
    )?;

    module.set(
        "till",
        lua.function("time.till", |_, t: Value| {
            let secs = TimeArg::from_value(&t, "time.till")?.to_secs_zoned("time.till")?;
            Ok(secs - timestamp_to_secs(Timestamp::now()))
        })?,
    )?;
    module.set(
        "ago",
        lua.function("time.ago", |_, t: Value| {
            let secs = TimeArg::from_value(&t, "time.ago")?.to_secs_zoned("time.ago")?;
            Ok(timestamp_to_secs(Timestamp::now()) - secs)
        })?,
    )?;

    module.set(
        "parse_civil_local",
        lua.function("time.parse_civil_local", |_, text: String| {
            let zone = local_zone();
            parse_civil(text.trim(), &zone, "time.parse_civil_local")
        })?,
    )?;

    module.set(
        "parse_fmt_local",
        lua.function(
            "time.parse_fmt_local",
            |_, (text, pattern): (String, String)| {
                let zone = local_zone();
                parse_fmt(text.trim(), &pattern, zone, "time.parse_fmt_local")
            },
        )?,
    )?;

    module.set(
        "format_rfc3339_local",
        lua.function("time.format_rfc3339_local", |_, t: Value| {
            let secs = TimeArg::from_value(&t, "time.format_rfc3339_local")?
                .to_secs_zoned("time.format_rfc3339_local")?;
            let ts = secs_to_timestamp(secs, "time.format_rfc3339_local")?;
            format_rfc3339_in(ts, local_zone(), "time.format_rfc3339_local")
        })?,
    )?;

    module.set(
        "format_fmt_local",
        lua.function(
            "time.format_fmt_local",
            |_, (t, pattern): (Value, String)| {
                let secs = TimeArg::from_value(&t, "time.format_fmt_local")?
                    .to_secs_zoned("time.format_fmt_local")?;
                let ts = secs_to_timestamp(secs, "time.format_fmt_local")?;
                format_pattern(ts, local_zone(), &pattern, "time.format_fmt_local")
            },
        )?,
    )?;

    for (name, negate) in [("add_local", false), ("sub_local", true)] {
        let what = format!("time.{name}");
        module.set(
            name,
            lua.function(
                format!("time.{name}"),
                move |_, (t, delta): (Value, Value)| {
                    let secs = TimeArg::from_value(&t, &what)?.to_secs_zoned(&what)?;
                    shift(secs, &delta, local_zone(), negate, &what)
                },
            )?,
        )?;
    }

    module.set(
        "format_civil_local",
        lua.function("time.format_civil_local", |_, t: Value| {
            let what = "time.format_civil_local";
            let secs = TimeArg::from_value(&t, what)?.to_secs_zoned(what)?;
            format_civil_in(secs_to_timestamp(secs, what)?, local_zone(), what)
        })?,
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value_only() -> Lua {
        let lua = Lua::new();
        register(&lua).unwrap();
        lua
    }

    fn with_host() -> Lua {
        let lua = value_only();
        register_host_time(&lua).unwrap();
        lua
    }

    #[test]
    fn rfc3339_absorbs_the_offset_into_one_instant() {
        let lua = value_only();
        let z: f64 = lua
            .load(r#"return time.parse_rfc3339("2026-08-10T12:00:00Z")"#)
            .eval()
            .unwrap();
        let plus: f64 = lua
            .load(r#"return time.parse_rfc3339("2026-08-10T14:00:00+02:00")"#)
            .eval()
            .unwrap();
        assert_eq!(z, plus, "the same instant in two spellings");
        assert_eq!(z, 1786363200.0);
    }

    #[test]
    fn rfc3339_requires_an_offset() {
        let lua = value_only();
        let err = lua
            .load(r#"return time.parse_rfc3339("2026-08-10T12:00:00")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("RFC 3339 requires"), "{err}");
    }

    #[test]
    fn format_rfc3339_round_trips_through_utc() {
        let lua = value_only();
        let s: String = lua
            .load(
                r#"return time.format_rfc3339_utc(time.parse_rfc3339("2026-08-10T14:00:00+02:00"))"#,
            )
            .eval()
            .unwrap();

        assert_eq!(s, "2026-08-10T12:00:00Z");
    }

    #[test]
    fn rfc2822_round_trips_through_utc() {
        let lua = value_only();
        let t: f64 = lua
            .load(r#"return time.parse_rfc2822("Thu, 29 Feb 2024 05:34:45 -0500")"#)
            .eval()
            .unwrap();

        let back: String = lua
            .load(format!("return time.format_rfc2822({t})"))
            .eval()
            .unwrap();

        assert_eq!(back, "Thu, 29 Feb 2024 10:34:45 -0000");
        let iso: String = lua
            .load(format!("return time.format_rfc3339_utc({t})"))
            .eval()
            .unwrap();
        assert_eq!(iso, "2024-02-29T10:34:45Z");
    }

    #[test]
    fn rfc2822_reads_an_http_date_header() {
        let lua = value_only();

        let t: f64 = lua
            .load(r#"return time.parse_rfc2822("Sat, 13 Jul 2024 15:09:59 GMT")"#)
            .eval()
            .unwrap();
        let iso: String = lua
            .load(format!("return time.format_rfc3339_utc({t})"))
            .eval()
            .unwrap();
        assert_eq!(iso, "2024-07-13T15:09:59Z");
    }

    #[test]
    fn imf_narrows_rfc2822_for_http() {
        let lua = value_only();

        let t: f64 = lua
            .load(r#"return time.parse_rfc3339("2024-02-05T05:34:45Z")"#)
            .eval()
            .unwrap();
        let imf: String = lua
            .load(format!("return time.format_imf({t})"))
            .eval()
            .unwrap();
        assert_eq!(imf, "Mon, 05 Feb 2024 05:34:45 GMT");
        assert_eq!(imf.len(), 29, "IMF-fixdate is a fixed 29 characters");
        let rfc: String = lua
            .load(format!("return time.format_rfc2822({t})"))
            .eval()
            .unwrap();
        assert_eq!(rfc, "Mon, 5 Feb 2024 05:34:45 -0000");

        let round: f64 = lua
            .load(format!("return time.parse_rfc2822({imf:?})"))
            .eval()
            .unwrap();
        assert_eq!(round, t);
    }

    #[test]
    fn rfc2822_rejects_an_iso_timestamp() {
        let lua = value_only();
        let err = lua
            .load(r#"return time.parse_rfc2822("2026-08-10T12:00:00Z")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("RFC 2822 expects"), "{err}");
    }

    #[test]
    fn format_fmt_takes_a_strftime_pattern() {
        let lua = value_only();
        let s: String = lua
            .load(r#"return time.format_fmt_utc(1786363200, "%Y-%m-%d %H:%M")"#)
            .eval()
            .unwrap();
        assert_eq!(s, "2026-08-10 12:00");
    }

    #[test]
    fn parse_fmt_reads_exactly_its_pattern() {
        let lua = value_only();
        let t: f64 = lua
            .load(r#"return time.parse_fmt_utc("10.08.2026", "%d.%m.%Y")"#)
            .eval()
            .unwrap();
        assert_eq!(t, 1786320000.0, "midnight UTC");

        let err = lua
            .load(r#"return time.parse_fmt_utc("2026-08-10", "%d.%m.%Y")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("could not read"), "{err}");
    }

    #[test]
    fn parse_civil_rejects_a_value_that_already_carries_an_offset() {
        let lua = value_only();
        let err = lua
            .load(r#"return time.parse_civil_utc("2026-08-10T12:00:00Z")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("carry no UTC offset"), "{err}");
    }

    #[test]
    fn parse_civil_utc_and_tz_agree_on_an_offset_less_reading() {
        let lua = value_only();
        let utc: f64 = lua
            .load(r#"return time.parse_civil_utc("2026-08-10T12:00:00")"#)
            .eval()
            .unwrap();
        assert_eq!(utc, 1786363200.0);

        let berlin: f64 = lua
            .load(r#"return time.parse_civil_tz("2026-08-10T12:00:00", "Europe/Berlin")"#)
            .eval()
            .unwrap();
        assert_eq!(berlin, utc - 7200.0);
    }

    #[test]
    fn parse_civil_resolves_the_dst_edges() {
        let lua = value_only();
        let (fall, spring): (String, String) = lua
            .load(
                r#"local f = time.parse_civil_tz("2026-10-25T02:30:00", "Europe/Berlin")
                   local s = time.parse_civil_tz("2026-03-29T02:30:00", "Europe/Berlin")
                   return time.format_rfc3339_tz(f, "Europe/Berlin"),
                          time.format_rfc3339_tz(s, "Europe/Berlin")"#,
            )
            .eval()
            .unwrap();
        assert_eq!(fall, "2026-10-25T02:30:00+02:00", "the earlier of the two");
        assert_eq!(spring, "2026-03-29T03:30:00+02:00", "shifted past the gap");
    }

    #[test]
    fn format_rfc3339_tz_follows_dst() {
        let lua = value_only();
        let summer: String = lua
            .load(r#"return time.format_rfc3339_tz(1786363200, "Europe/Berlin")"#)
            .eval()
            .unwrap();
        let winter: String = lua
            .load(
                r#"return time.format_rfc3339_tz(time.parse_rfc3339("2026-01-10T12:00:00Z"),
                                                   "Europe/Berlin")"#,
            )
            .eval()
            .unwrap();
        assert_eq!(summer, "2026-08-10T14:00:00+02:00");
        assert_eq!(winter, "2026-01-10T13:00:00+01:00");
    }

    #[test]
    fn offsets_and_zone_names_are_not_confused_for_each_other() {
        let lua = value_only();
        let err = lua
            .load(r#"return time.format_rfc3339_tz(1, "+02:00")"#)
            .eval::<String>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("Europe/Berlin"), "{err}");

        let err = lua
            .load(r#"return time.format_rfc3339_tz(1, "Mars/Olympus")"#)
            .eval::<String>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("does not know the time zone"), "{err}");
    }

    #[test]
    fn an_offset_where_a_pattern_belongs_is_rejected() {
        let lua = value_only();
        let err = lua
            .load(r#"return time.format_fmt_tz(1, "+05:30", "Europe/Berlin")"#)
            .eval::<String>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("check the argument order"), "{err}");

        let s: String = lua
            .load(r#"return time.format_fmt_utc(1786363200, "%Y")"#)
            .eval()
            .unwrap();
        assert_eq!(s, "2026");
    }

    #[test]
    fn one_grammar_reads_every_delta_spelling() {
        let lua = value_only();
        for src in [r#""1h 30min""#, r#""1h30m""#, r#""90m""#, "5400"] {
            let secs: f64 = lua
                .load(format!("return time.parse_delta({src})"))
                .eval()
                .unwrap();
            assert_eq!(secs, 5400.0, "{src}");
        }
    }

    #[test]
    fn every_delta_taker_shares_the_one_coercion() {
        let lua = value_only();
        let same: bool = lua
            .load(
                r#"return time.truncate("1h30m", "m") == time.parse_delta("1h30m")
                   and time.add_utc(0, "1h30m") == time.parse_delta("1h30m")
                   and time.format_delta("1h30m") == time.format_delta(5400)"#,
            )
            .eval()
            .unwrap();
        assert!(same);
    }

    #[test]
    fn a_bare_number_in_a_string_is_rejected_with_the_fix() {
        let lua = value_only();
        let err = lua
            .load(r#"return time.parse_delta("1200")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("needs a unit"), "{err}");

        let secs: f64 = lua.load("return time.parse_delta(1200)").eval().unwrap();
        assert_eq!(secs, 1200.0);
    }

    #[test]
    fn fixed_units_are_deltas_but_calendar_units_are_not() {
        let lua = value_only();
        let day: f64 = lua.load(r#"return time.parse_delta("1d")"#).eval().unwrap();
        assert_eq!(day, 86400.0, "a day is 24h here");
        let week: f64 = lua.load(r#"return time.parse_delta("1w")"#).eval().unwrap();
        assert_eq!(week, 604800.0);

        for src in [
            r#""1month""#,
            r#""2months""#,
            r#""1M""#,
            r#""1year""#,
            r#""1y""#,
            r#""1yr""#,
            r#""2yrs""#,
            r#""1h 1yr""#,
        ] {
            let err = lua
                .load(format!("return time.parse_delta({src})"))
                .eval::<f64>()
                .unwrap_err()
                .to_string();
            assert!(err.contains("time.add_utc"), "{src}: {err}");
        }
    }

    #[test]
    fn add_anchors_calendar_units_at_the_timestamp() {
        let lua = value_only();

        let s: String = lua
            .load(
                r#"return time.format_rfc3339_utc(time.add_utc(
                       time.parse_rfc3339("2026-01-31T00:00:00Z"), "1M"))"#,
            )
            .eval()
            .unwrap();
        assert_eq!(s, "2026-02-28T00:00:00Z");
    }

    #[test]
    fn add_reads_every_calendar_spelling_as_calendar_units() {
        let lua = value_only();

        for spelling in ["1y", "1yr", "1year", "12M", "12months"] {
            let s: String = lua
                .load(format!(
                    r#"return time.format_rfc3339_utc(time.add_utc(
                           time.parse_rfc3339("2024-01-31T00:00:00Z"), "{spelling}"))"#
                ))
                .eval()
                .unwrap();
            assert_eq!(s, "2025-01-31T00:00:00Z", "{spelling}");
        }
        let s: String = lua
            .load(
                r#"return time.format_rfc3339_utc(time.sub_utc(
                       time.parse_rfc3339("2024-03-31T00:00:00Z"), "1yr 1M"))"#,
            )
            .eval()
            .unwrap();
        assert_eq!(s, "2023-02-28T00:00:00Z");
    }

    #[test]
    fn add_refuses_a_fractional_or_signed_calendar_count() {
        let lua = value_only();
        for src in [r#""1.5M""#, r#""-1M""#, r#""0.5yr""#] {
            let err = lua
                .load(format!("return time.add_utc(0, {src})"))
                .eval::<f64>()
                .unwrap_err()
                .to_string();
            assert!(err.contains("whole, unsigned count"), "{src}: {err}");
        }
    }

    #[test]
    fn add_and_sub_are_inverses_on_fixed_units() {
        let lua = value_only();
        let round: f64 = lua
            .load(r#"return time.sub_utc(time.add_utc(1786363200, "1h"), "1h")"#)
            .eval()
            .unwrap();
        assert_eq!(round, 1786363200.0);
    }

    #[test]
    fn add_tz_anchors_in_the_named_zone() {
        let lua = value_only();

        let s: String = lua
            .load(
                r#"local t = time.parse_rfc3339("2026-01-31T12:00:00Z")
                   return time.format_rfc3339_tz(time.add_tz(t, "1M", "Europe/Berlin"),
                                                  "Europe/Berlin")"#,
            )
            .eval()
            .unwrap();
        assert_eq!(s, "2026-02-28T13:00:00+01:00");
    }

    #[test]
    fn units_build_deltas_from_a_count() {
        let lua = value_only();
        let (m, h, d): (f64, f64, f64) = lua
            .load("return time.minutes(2), time.hours(2), time.days(2)")
            .eval()
            .unwrap();
        assert_eq!((m, h, d), (120.0, 7200.0, 172_800.0));
    }

    #[test]
    fn truncate_floors_to_whole_units() {
        let lua = value_only();
        for (src, want) in [
            ("time.truncate(7500, \"h\")", 7200.0),
            ("time.truncate(90, \"m\")", 60.0),
            ("time.truncate(180000, \"d\")", 172800.0),
        ] {
            let got: f64 = lua.load(format!("return {src}")).eval().unwrap();
            assert_eq!(got, want, "{src}");
        }
    }

    #[test]
    fn count_returns_the_unit_count_not_seconds() {
        let lua = value_only();
        for (src, want) in [
            ("time.count(7500, \"h\")", 2.0),
            ("time.count(90, \"m\")", 1.0),
        ] {
            let got: f64 = lua.load(format!("return {src}")).eval().unwrap();
            assert_eq!(got, want, "{src}");
        }
    }

    #[test]
    fn truncate_and_count_reject_calendar_units() {
        let lua = value_only();
        for unit in ["ms", "month", "y", "w"] {
            let err = lua
                .load(format!(r#"return time.truncate(5400, "{unit}")"#))
                .eval::<f64>()
                .unwrap_err()
                .to_string();
            assert!(err.contains("does not know the unit"), "{unit}: {err}");
        }
    }

    #[test]
    fn the_clock_half_is_absent_without_host_io() {
        let lua = value_only();
        let missing: bool = lua
            .load(
                "return time.now == nil and time.parse_civil_local == nil \
                 and time.format_rfc3339_local == nil and time.till == nil \
                 and time.ago == nil",
            )
            .eval()
            .unwrap();
        assert!(missing, "the ambient half must not leak into ied");

        let present: bool = lua
            .load(
                "return time.parse_rfc3339 ~= nil and time.parse_delta ~= nil \
                 and time.parse_rfc2822 ~= nil and time.format_rfc2822 ~= nil \
                 and time.format_imf ~= nil and time.parse_civil_tz ~= nil \
                 and time.format_rfc3339_tz ~= nil",
            )
            .eval()
            .unwrap();
        assert!(present);
    }

    #[test]
    fn format_delta_decomposes_down_from_days() {
        let lua = value_only();
        for (secs, want) in [
            (5400.0, "1h 30m"),
            (353102.0, "4d 2h 5m 2s"),
            (345600.0, "4d"),
            (90.0, "1m 30s"),
            (0.0, "0s"),
            (0.5, "0s"),
        ] {
            let s: String = lua
                .load(format!("return time.format_delta({secs})"))
                .eval()
                .unwrap();
            assert_eq!(s, want, "{secs}");
        }
    }

    #[test]
    fn format_delta_round_trips_through_parse_delta() {
        let lua = value_only();
        for secs in [5400.0, 353102.0, 345600.0, 90.0, 1.0] {
            let back: f64 = lua
                .load(format!(
                    "return time.parse_delta(time.format_delta({secs}))"
                ))
                .eval()
                .unwrap();
            assert_eq!(back, secs, "{secs}");
        }
    }

    #[test]
    fn a_negative_delta_prints_with_a_leading_minus() {
        let lua = value_only();
        let s: String = lua.load("return time.format_delta(-90)").eval().unwrap();
        assert_eq!(s, "-1m 30s");

        assert!(
            lua.load(r#"return time.parse_delta("-90s")"#)
                .eval::<f64>()
                .is_err()
        );
    }

    #[test]
    fn parse_guesses_are_gone_but_civil_local_exists_under_host_io() {
        let lua = with_host();
        let naive: f64 = lua
            .load(r#"return time.parse_civil_local("2026-08-10T12:00:00")"#)
            .eval()
            .unwrap();

        let at = Timestamp::from_second(1786363200).unwrap();
        let expected = 1786363200.0 - f64::from(local_zone().to_offset(at).seconds());
        assert_eq!(naive, expected);
    }

    #[test]
    fn a_day_is_24h_in_every_zone() {
        let lua = value_only();

        let same: bool = lua
            .load(
                r#"local t = time.parse_rfc3339("2026-03-28T12:00:00Z")
                   local z = "Europe/Berlin"
                   return time.add_tz(t, "1d", z) == time.add_tz(t, 86400, z)
                      and time.add_tz(t, "1d", z) == time.add_tz(t, time.days(1), z)"#,
            )
            .eval()
            .unwrap();
        assert!(same);
    }

    #[test]
    fn add_reads_parse_delta_grammar_plus_months_and_years() {
        let lua = value_only();
        let (a, b, c): (String, String, String) = lua
            .load(
                r#"local t = time.parse_rfc3339("2026-01-31T00:00:00Z")
                   return time.format_rfc3339_utc(time.add_utc(t, "1M 1d")),
                          time.format_rfc3339_utc(time.add_utc(t, "1y")),
                          time.format_rfc3339_utc(time.sub_utc(t, "1month 2h"))"#,
            )
            .eval()
            .unwrap();
        assert_eq!(a, "2026-03-01T00:00:00Z");
        assert_eq!(b, "2027-01-31T00:00:00Z");
        assert_eq!(c, "2025-12-30T22:00:00Z");

        for bad in ["PT1H", "-1h", "2h ago"] {
            assert!(
                lua.load(format!(r#"return time.add_utc(0, "{bad}")"#))
                    .eval::<f64>()
                    .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn errors_carry_the_time_prefix() {
        let lua = value_only();
        let err = lua
            .load(r#"return time.add_utc(0, "nonsense")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("time.add_utc"), "{err}");
        let err = lua
            .load(r#"return time.hours("2h")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("time.hours"), "{err}");
    }

    #[test]
    fn delta_error_hints_name_the_actual_problem() {
        let lua = value_only();
        let err = lua
            .load(r#"return time.parse_delta("-90s")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("unsigned") && err.contains("sub_utc"), "{err}");
        let err = lua
            .load(r#"return time.parse_delta("1.5")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("pass the number 1.5"), "{err}");
    }

    #[test]
    fn rfc3339_keeps_subseconds_and_rounding_never_overflows() {
        let lua = value_only();
        let s: String = lua
            .load("return time.format_rfc3339_utc(1786363200.5)")
            .eval()
            .unwrap();
        assert_eq!(s, "2026-08-10T12:00:00.5Z");
        let s: String = lua
            .load("return time.format_rfc3339_utc(1786363200.9999999999)")
            .eval()
            .unwrap();
        assert_eq!(s, "2026-08-10T12:00:01Z");
    }

    #[test]
    fn civil_formatters_invert_the_parsers() {
        let lua = value_only();
        let (u, tz): (String, String) = lua
            .load(
                r#"local t = time.parse_civil_tz("2026-08-10T12:00:00", "Europe/Berlin")
                   return time.format_civil_utc(t), time.format_civil_tz(t, "Europe/Berlin")"#,
            )
            .eval()
            .unwrap();
        assert_eq!(u, "2026-08-10T10:00:00");
        assert_eq!(tz, "2026-08-10T12:00:00");
    }

    #[test]
    fn parse_fmt_rejects_an_offset_and_a_pattern_without_conversions() {
        let lua = value_only();
        let err = lua
            .load(r#"return time.parse_fmt_utc("2026-08-10 +0200", "%Y-%m-%d %z")"#)
            .eval::<f64>()
            .unwrap_err()
            .to_string();
        assert!(err.contains("override the zone"), "{err}");
        assert!(
            lua.load(r#"return time.format_fmt_utc(0, "plain")"#)
                .eval::<String>()
                .is_err()
        );
    }

    #[test]
    fn a_timestamp_string_may_be_rfc2822() {
        let lua = value_only();
        let s: String = lua
            .load(r#"return time.format_rfc3339_utc("Sat, 13 Jul 2024 15:09:59 GMT")"#)
            .eval()
            .unwrap();
        assert_eq!(s, "2024-07-13T15:09:59Z");
    }

    #[test]
    fn a_bare_date_is_midnight() {
        let lua = with_host();
        let date: f64 = lua
            .load(r#"return time.parse_civil_local("2026-08-10")"#)
            .eval()
            .unwrap();
        let noon: f64 = lua
            .load(r#"return time.parse_civil_local("2026-08-10T12:00:00")"#)
            .eval()
            .unwrap();
        assert_eq!(noon - date, 43200.0, "midnight is 12h before noon");
    }

    #[test]
    fn till_and_ago_are_now_relative_and_opposite_signed() {
        let lua = with_host();
        let (till, ago): (f64, f64) = lua
            .load(
                "local t = time.now() - 60 \
                 return time.till(t), time.ago(t)",
            )
            .eval()
            .unwrap();
        assert!((till - -60.0).abs() < 5.0, "{till}");
        assert!((ago - 60.0).abs() < 5.0, "{ago}");
    }

    #[test]
    fn format_rfc3339_local_carries_a_real_offset() {
        let lua = with_host();
        let s: String = lua
            .load("return time.format_rfc3339_local(1786363200)")
            .eval()
            .unwrap();

        assert!(
            s.ends_with('Z') || s.contains('+') || s[10..].contains('-'),
            "{s}"
        );
    }

    #[test]
    fn now_is_fractional_seconds_near_the_epoch_scale() {
        let lua = with_host();
        let now: f64 = lua.load("return time.now()").eval().unwrap();

        assert!(now > 1_577_836_800.0 && now < 4_102_444_800.0, "{now}");
    }
}
