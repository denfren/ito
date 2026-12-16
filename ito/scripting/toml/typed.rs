use std::cmp::Ordering;
use std::marker::PhantomData;

use mlua::{Lua, Table, Value as LuaValue};
use tomlito::{Date, Datetime, DatetimeKind, Offset, Time};

use crate::scripting::args::LuaExt;
use crate::scripting::datum::{self, Fmt};
use crate::scripting::opts::int_of;
use crate::scripting::value::{Typed, Value};

pub fn type_name(d: &Datetime) -> &'static str {
    match d.kind() {
        DatetimeKind::LocalDate => DateK::NAME,
        DatetimeKind::LocalTime => TimeK::NAME,
        DatetimeKind::LocalDateTime | DatetimeKind::OffsetDateTime => DateTimeK::NAME,
    }
}

pub trait Kind: 'static {
    const NAME: &'static str;
}

pub struct DateK;
pub struct TimeK;
pub struct DateTimeK;

impl Kind for DateK {
    const NAME: &'static str = "toml.date";
}
impl Kind for TimeK {
    const NAME: &'static str = "toml.time";
}
impl Kind for DateTimeK {
    const NAME: &'static str = "toml.datetime";
}

pub fn field(lua: &Lua, d: &Datetime, name: &str) -> mlua::Result<LuaValue> {
    let has: &[&str] = match type_name(d) {
        DateK::NAME => &["year", "month", "day"],
        TimeK::NAME => &["hour", "minute", "second", "nano"],
        _ => &[
            "year", "month", "day", "hour", "minute", "second", "nano", "offset",
        ],
    };
    if !has.contains(&name) {
        return Err(mlua::Error::runtime(format!(
            "{} has no field `{name}` (it has {})",
            type_name(d),
            has.join(", ")
        )));
    }
    let date = d.date();
    let time = d.time();
    Ok(match name {
        "year" => LuaValue::Integer(date.map_or(0, |x| x.year().into())),
        "month" => LuaValue::Integer(date.map_or(0, |x| x.month().into())),
        "day" => LuaValue::Integer(date.map_or(0, |x| x.day().into())),
        "hour" => LuaValue::Integer(time.map_or(0, |x| x.hour().into())),
        "minute" => LuaValue::Integer(time.map_or(0, |x| x.minute().into())),
        "second" => LuaValue::Integer(time.map_or(0, |x| x.second().into())),
        "nano" => LuaValue::Integer(time.map_or(0, |x| x.nanosecond() as _)),
        _ => match d.offset() {
            Some(Offset::Z) => LuaValue::String(lua.create_string("Z")?),
            Some(Offset::Minutes(m)) => LuaValue::Integer(m.into()),
            None => LuaValue::Nil,
        },
    })
}

pub fn order(a: &Datetime, b: &Datetime) -> Result<Ordering, String> {
    let key = |d: &Datetime| {
        (
            d.date().map(|x| (x.year(), x.month(), x.day())),
            d.time()
                .map(|x| (x.hour(), x.minute(), x.second(), x.nanosecond())),
        )
    };
    match (a.offset(), b.offset()) {
        (None, None) => Ok(key(a).cmp(&key(b))),
        (Some(_), Some(_)) => Err(
            "a toml.datetime with an offset has no order (`==` compares its fields)".to_string(),
        ),
        _ => Err(
            "a local and an offset toml.datetime cannot be compared (an offset date-time has no order)"
                .to_string(),
        ),
    }
}

pub fn register(lua: &Lua, module: &Table) -> mlua::Result<()> {
    module.set(
        "date",
        lua.function("toml.date", |lua, arg: LuaValue| {
            let d = construct::<DateK>(&arg, DatetimeKind::LocalDate, |f| {
                let date = Date::new(
                    f.int("year", 0, 9999)? as u16,
                    f.int("month", 1, 12)? as u8,
                    f.int("day", 1, 31)? as u8,
                )
                .map_err(|e| f.invalid(e))?;
                Ok(Datetime::from(date))
            })?;
            datum::made(lua, Value::Typed(Typed::Toml(d)), Fmt::Toml, "value")
        })?,
    )?;
    module.set(
        "time",
        lua.function("toml.time", |lua, arg: LuaValue| {
            let d = construct::<TimeK>(&arg, DatetimeKind::LocalTime, |f| {
                Ok(Datetime::from(f.time()?))
            })?;
            datum::made(lua, Value::Typed(Typed::Toml(d)), Fmt::Toml, "value")
        })?,
    )?;
    module.set(
        "datetime",
        lua.function("toml.datetime", |lua, arg: LuaValue| {
            let d = construct::<DateTimeK>(&arg, DatetimeKind::LocalDateTime, |f| {
                let date = Date::new(
                    f.int("year", 0, 9999)? as u16,
                    f.int("month", 1, 12)? as u8,
                    f.int("day", 1, 31)? as u8,
                )
                .map_err(|e| f.invalid(e))?;
                let time = f.time()?;
                let offset = f.offset()?;
                Datetime::new(Some(date), Some(time), offset).map_err(|e| f.invalid(e))
            })?;
            datum::made(lua, Value::Typed(Typed::Toml(d)), Fmt::Toml, "value")
        })?,
    )?;
    Ok(())
}

struct Fields<'a, K> {
    table: &'a Table,
    seen: std::cell::RefCell<Vec<String>>,
    kind: PhantomData<K>,
}

impl<K: Kind> Fields<'_, K> {
    fn err(&self, msg: impl std::fmt::Display) -> mlua::Error {
        mlua::Error::runtime(format!("{}: {msg}", K::NAME))
    }

    fn invalid(&self, e: tomlito::InvalidInput) -> mlua::Error {
        self.err(e.reason)
    }

    fn int(&self, name: &str, min: i64, max: i64) -> mlua::Result<i64> {
        self.opt_int(name, min, max)?
            .ok_or_else(|| self.err(format!("`{name}` is missing")))
    }

    fn opt_int(&self, name: &str, min: i64, max: i64) -> mlua::Result<Option<i64>> {
        self.seen.borrow_mut().push(name.to_string());
        let v: LuaValue = self.table.get(name)?;
        if matches!(v, LuaValue::Nil) {
            return Ok(None);
        }
        match int_of(&v) {
            Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
            _ => Err(self.err(format!("bad `{name}` (expected an integer {min} to {max})"))),
        }
    }

    fn time(&self) -> mlua::Result<Time> {
        let nano = self.opt_int("nano", 0, 999_999_999)?.unwrap_or(0);
        Time::new(
            self.int("hour", 0, 23)? as u8,
            self.int("minute", 0, 59)? as u8,
            self.opt_int("second", 0, 60)?.unwrap_or(0) as u8,
            nano as u32,
        )
        .map_err(|e| self.invalid(e))
    }

    fn offset(&self) -> mlua::Result<Option<Offset>> {
        self.seen.borrow_mut().push("offset".into());
        let v: LuaValue = self.table.get("offset")?;
        match &v {
            LuaValue::Nil => Ok(None),
            LuaValue::String(s) if s.to_str()? == "Z" => Ok(Some(Offset::Z)),
            other => match int_of(other) {
                Some(m) => i16::try_from(m)
                    .ok()
                    .and_then(|m| Offset::minutes(m).ok())
                    .map(Some)
                    .ok_or_else(|| {
                        self.err(format!(
                            "bad `offset` (the offset of {m} minutes is beyond ±23:59)"
                        ))
                    }),
                None => Err(self.err(
                    "bad `offset` (expected \"Z\" or an integer number of minutes east of UTC)",
                )),
            },
        }
    }

    fn finish(&self) -> mlua::Result<()> {
        let seen = self.seen.borrow();
        for pair in self.table.pairs::<LuaValue, LuaValue>() {
            let (k, _) = pair?;
            let name = match &k {
                LuaValue::String(s) => s.to_str()?.to_string(),
                other => format!("<{}>", other.type_name()),
            };
            if !seen.contains(&name) {
                let expected = match K::NAME {
                    "toml.date" => "year, month, day",
                    "toml.time" => "hour, minute, second, nano",
                    _ => "year, month, day, hour, minute, second, nano, offset",
                };
                return Err(self.err(format!("unknown field `{name}` (expected {expected})")));
            }
        }
        Ok(())
    }
}

fn construct<K: Kind>(
    arg: &LuaValue,
    want: DatetimeKind,
    build: impl FnOnce(&Fields<K>) -> mlua::Result<Datetime>,
) -> mlua::Result<Datetime> {
    let bad = |m: String| mlua::Error::runtime(format!("{}: {m}", K::NAME));
    match arg {
        LuaValue::Table(t) => {
            let f = Fields::<K> {
                table: t,
                seen: Default::default(),
                kind: PhantomData,
            };
            let d = build(&f)?;
            f.finish()?;
            Ok(d)
        }
        LuaValue::String(s) => {
            let s = s.to_str()?;
            let d: Datetime = s
                .parse()
                .map_err(|_| bad(format!("`{s}` is not a TOML {}", noun(want))))?;
            let fits = match want {
                DatetimeKind::LocalDateTime => matches!(
                    d.kind(),
                    DatetimeKind::LocalDateTime | DatetimeKind::OffsetDateTime
                ),
                w => d.kind() == w,
            };
            if !fits {
                return Err(bad(format!("`{s}` is not a TOML {}", noun(want))));
            }
            Ok(d)
        }
        other => Err(bad(format!(
            "expected a table of fields or TOML text, got {}",
            match other {
                LuaValue::Integer(_) | LuaValue::Number(_) => "number",
                o => o.type_name(),
            }
        ))),
    }
}

fn noun(k: DatetimeKind) -> &'static str {
    match k {
        DatetimeKind::LocalDate => "date (like 2024-01-02)",
        DatetimeKind::LocalTime => "time (like 07:32:00)",
        _ => "date-time (like 2024-01-02T07:32:00 or 2024-01-02T07:32:00Z)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua() -> Lua {
        let lua = Lua::new();
        crate::scripting::null::register(&lua).unwrap();
        crate::scripting::codec::register_array(&lua).unwrap();
        crate::scripting::toml::register(&lua).unwrap();
        lua
    }

    fn ev<T: mlua::FromLua>(src: &str) -> T {
        lua().load(src).eval().unwrap()
    }

    fn err(src: &str) -> String {
        lua().load(src).eval::<LuaValue>().unwrap_err().to_string()
    }

    #[test]
    fn constructors_and_typeof() {
        let s: String = ev(r#"
            local d = toml.date{year = 2024, month = 1, day = 2}
            local t = toml.time{hour = 7, minute = 32, second = 0}
            local l = toml.datetime{year = 2024, month = 1, day = 2, hour = 7, minute = 32, second = 0}
            local o = toml.datetime{year = 2024, month = 1, day = 2, hour = 7, minute = 32, second = 0, offset = "Z"}
            return table.concat({typeof(d), typeof(t), typeof(l), typeof(o)}, " ")"#);
        assert_eq!(s, "toml.date toml.time toml.datetime toml.datetime");
    }

    #[test]
    fn tostring_is_what_parse_gives() {
        let s: String = ev(r#"
            local src = [[a = 1979-05-27T07:32:00.5-07:00
b = 07:32:00
c = 1979-05-27
d = 1979-05-27T07:32:00]]
            local p = toml.parse(src)
            local v = {
              a = toml.datetime{year = 1979, month = 5, day = 27, hour = 7, minute = 32, second = 0, nano = 500000000, offset = -420},
              b = toml.time{hour = 7, minute = 32, second = 0},
              c = toml.date{year = 1979, month = 5, day = 27},
              d = toml.datetime{year = 1979, month = 5, day = 27, hour = 7, minute = 32, second = 0},
            }
            for k, x in v do assert(tostring(x) == p[k], k .. " " .. tostring(x) .. " " .. p[k]) end
            return "ok""#);
        assert_eq!(s, "ok");
    }

    #[test]
    fn fields() {
        let s: String = ev(r#"
            local o = toml.datetime{year = 2024, month = 2, day = 29, hour = 23, minute = 59, second = 60, nano = 5, offset = 90}
            local z = toml.datetime{year = 2024, month = 2, day = 29, hour = 1, minute = 2, second = 3, offset = "Z"}
            local l = toml.datetime{year = 2024, month = 2, day = 29, hour = 1, minute = 2, second = 3}
            return table.concat({o.year, o.month, o.day, o.hour, o.minute, o.second, o.nano, o.offset, z.offset, tostring(l.offset)}, " ")"#);
        assert_eq!(s, "2024 2 29 23 59 60 5 90 Z nil");
    }

    #[test]
    fn unknown_field_and_immutable() {
        assert!(
            err("return toml.date('2024-01-02').hour")
                .contains("toml.date has no field `hour` (it has year, month, day)")
        );
        assert!(
            err("local d = toml.date('2024-01-02') d.year = 1")
                .contains("toml.date is immutable, make a new one")
        );
    }

    #[test]
    fn equality_and_order() {
        let s: String = ev(r#"
            local a = toml.date('2024-01-02')
            local b = toml.date{year = 2024, month = 1, day = 2}
            local c = toml.date('2024-01-03')
            local t1, t2 = toml.time('01:00:00'), toml.time('01:00:00.5')
            local z = toml.datetime('2024-01-01T12:00:00Z')
            local p = toml.datetime('2024-01-01T13:00:00+02:00')
            local q = toml.datetime('2024-01-01T13:00:00+00:00')
            local l1, l2 = toml.datetime('2024-01-01T12:00:00'), toml.datetime('2024-01-01T12:00:01')
            return table.concat({tostring(a == b), tostring(a == c), tostring(a < c), tostring(c <= a),
              tostring(t1 < t2), tostring(l1 < l2), tostring(l2 <= l1), tostring(a ~= b),
              tostring(z == q), tostring(z == p)}, " ")"#);
        assert_eq!(s, "true false true false true true false false false false");

        for e in [
            "return toml.datetime('2024-01-01T12:00:00Z') < toml.datetime('2024-01-01T13:00:00Z')",
            "return toml.datetime('2024-01-01T12:00:00Z') <= toml.datetime('2024-01-01T12:00:00Z')",
        ] {
            assert!(err(e).contains("with an offset has no order"), "{e}");
        }
        assert!(
            err("return toml.datetime('2024-01-01T12:00:00Z') < toml.datetime('2024-01-01T12:00:00')")
                .contains("a local and an offset toml.datetime cannot be compared")
        );
        assert!(
            err("return toml.date('2024-01-01') < toml.time('01:00:00')")
                .contains("attempt to compare toml.date < toml.time")
        );

        assert!(!ev::<bool>(
            "return toml.date('2024-01-01') == toml.time('01:00:00')"
        ));
        assert!(!ev::<bool>(
            "return toml.date('2024-01-01') == '2024-01-01'"
        ));
    }

    #[test]
    fn calendar_and_range_validation() {
        let e = err("return toml.date{year = 2023, month = 2, day = 29}");
        assert!(
            e.contains("toml.date: ") && e.contains("February") || e.contains("has 28 days"),
            "{e}"
        );
        assert!(err("return toml.date{year = 2024, month = 13, day = 1}").contains("bad `month`"));
        assert!(err("return toml.date{year = 10000, month = 1, day = 1}").contains("bad `year`"));
        assert!(err("return toml.date{year = 2024.5, month = 1, day = 1}").contains("bad `year`"));
        assert!(err("return toml.date{year = '2024', month = 1, day = 1}").contains("bad `year`"));
        assert!(err("return toml.time{hour = 24, minute = 0, second = 0}").contains("bad `hour`"));
        assert!(
            err("return toml.time{hour = 0, minute = 0, second = 0, nano = 1000000000}")
                .contains("bad `nano`")
        );

        assert_eq!(
            ev::<String>("return tostring(toml.time{hour = 7, minute = 30})"),
            "07:30:00"
        );
        assert!(err("return toml.date{year = 2024, month = 1}").contains("`day` is missing"));
        let o = err(
            "return toml.datetime{year = 2024, month = 1, day = 1, hour = 0, minute = 0, second = 0, offset = 1440}",
        );
        assert!(o.contains("bad `offset`") || o.contains("±23:59"), "{o}");
        assert!(
            err("return toml.datetime{year = 2024, month = 1, day = 1, hour = 0, minute = 0, second = 0, offset = 'UTC'}")
                .contains("expected \"Z\" or an integer")
        );
    }

    #[test]
    fn unknown_fields_and_bad_arguments() {
        let e = err("return toml.date{year = 2024, month = 1, day = 1, hour = 1}");
        assert!(
            e.contains("toml.date: unknown field `hour` (expected year, month, day)"),
            "{e}"
        );
        assert!(
            err("return toml.date(1)")
                .contains("expected a table of fields or TOML text, got number")
        );
        assert!(err("return toml.date()").contains("got nil"));
    }

    #[test]
    fn text_form_is_strict_and_kind_checked() {
        assert_eq!(
            ev::<String>("return tostring(toml.date('2024-01-02'))"),
            "2024-01-02"
        );
        assert_eq!(
            ev::<String>("return tostring(toml.datetime('2024-01-02 07:32Z'))"),
            "2024-01-02T07:32:00Z"
        );
        assert!(err("return toml.date('2024-02-30')").contains("is not a TOML date"));
        assert!(err("return toml.date('07:32:00')").contains("is not a TOML date"));
        assert!(err("return toml.time('2024-01-02')").contains("is not a TOML time"));
        assert!(err("return toml.datetime('2024-01-02')").contains("is not a TOML date-time"));
        assert!(err("return toml.date('nonsense')").contains("is not a TOML date"));
    }
}
