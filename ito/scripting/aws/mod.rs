pub mod autoscaling;
pub mod cloudtrail;
pub mod cloudwatch;
pub mod config;
pub mod dynamodb;
pub mod ec2;
pub mod s3;

use std::error::Error as StdError;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use crate::scripting::argcheck::{err_in, strict_bool};
use mlua::{AnyUserData, Lua, MultiValue, Result as LuaResult, Table, UserData, Value};

pub(crate) type BoxError = Box<dyn StdError + Send + Sync>;

pub(crate) fn format_error_chain(err: &BoxError) -> String {
    let mut parts = vec![err.to_string()];
    let mut source: Option<&(dyn StdError + 'static)> = err.source();
    while let Some(e) = source {
        let msg = e.to_string();

        if parts.last().map(String::as_str) != Some(msg.as_str()) {
            parts.push(msg);
        }
        source = e.source();
    }
    parts.join(": ")
}

pub(crate) fn value_to_string_list(value: Value) -> LuaResult<Vec<String>> {
    string_list("argument", value)
}

pub(crate) fn string_list(ctx: &str, value: Value) -> LuaResult<Vec<String>> {
    let out = match value {
        Value::String(s) => vec![s.to_str()?.to_string()],
        Value::Table(t) => {
            let mut out = Vec::new();
            for v in t.sequence_values::<Value>() {
                match v? {
                    Value::String(s) => out.push(s.to_str()?.to_string()),
                    other => {
                        return Err(err_in(
                            ctx,
                            format!("expected an array of strings, found {}", other.type_name()),
                        ));
                    }
                }
            }
            out
        }
        other => {
            return Err(err_in(
                ctx,
                format!(
                    "expected string or array of strings, got {}",
                    other.type_name()
                ),
            ));
        }
    };
    if out.is_empty() {
        return Err(err_in(
            ctx,
            "expected at least one value, got an empty list",
        ));
    }
    if out.iter().any(String::is_empty) {
        return Err(err_in(ctx, "values must not be empty strings"));
    }
    Ok(out)
}

pub(crate) fn non_empty(ctx: &str, s: String) -> LuaResult<String> {
    if s.is_empty() {
        return Err(err_in(ctx, "expected a non-empty string"));
    }
    Ok(s)
}

pub(crate) fn time_arg(
    ctx: &str,
    name: &str,
    value: &Value,
) -> LuaResult<aws_smithy_types::DateTime> {
    let secs = match value {
        Value::Integer(n) => *n as f64,
        Value::Number(n) => *n,
        Value::String(s) => {
            let text = s.to_str()?;
            let ts = text.trim().parse::<jiff::Timestamp>().map_err(|e| {
                err_in(
                    ctx,
                    format!("'{name}' could not read '{text}' as an RFC 3339 timestamp ({e})"),
                )
            })?;
            return Ok(aws_smithy_types::DateTime::from_secs_and_nanos(
                ts.as_second(),
                ts.subsec_nanosecond() as u32,
            ));
        }
        other => {
            return Err(err_in(
                ctx,
                format!(
                    "'{name}' must be Unix seconds or an RFC 3339 string, got {}",
                    other.type_name()
                ),
            ));
        }
    };
    if !secs.is_finite() {
        return Err(err_in(
            ctx,
            format!("'{name}' must be a finite number of seconds since the epoch, got {secs}"),
        ));
    }
    Ok(aws_smithy_types::DateTime::from_secs_f64(secs))
}

pub(crate) fn is_not_found(
    err: &impl aws_smithy_types::error::metadata::ProvideErrorMetadata,
) -> bool {
    err.code().is_some_and(|c| c.ends_with(".NotFound"))
}

pub(crate) fn array(lua: &Lua, t: Table) -> Table {
    crate::scripting::codec::array(lua, t)
}

pub(crate) fn date_to_string(dt: &aws_smithy_types::DateTime) -> Option<String> {
    dt.fmt(aws_smithy_types::date_time::Format::DateTime).ok()
}

pub(crate) fn respond(lua: &Lua, ok: bool, data: Value) -> LuaResult<MultiValue> {
    let env = lua.create_table()?;
    env.raw_set("ok", ok)?;
    Ok(MultiValue::from_vec(vec![Value::Table(env), data]))
}

pub(crate) struct LazyClient<C> {
    cell: tokio::sync::Mutex<Option<C>>,
}

impl<C: Clone> LazyClient<C> {
    fn new() -> Self {
        Self {
            cell: tokio::sync::Mutex::new(None),
        }
    }

    async fn get(&self, build: impl FnOnce(&aws_config::SdkConfig) -> C) -> C {
        let mut guard = self.cell.lock().await;
        match &*guard {
            Some(client) => client.clone(),
            None => {
                let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
                let built = build(&config);
                *guard = Some(built.clone());
                built
            }
        }
    }
}

#[derive(Clone)]
pub(crate) enum ClientSource {
    Ambient(Rc<LazyClient<Client>>),

    Explicit {
        config: Rc<aws_config::SdkConfig>,

        path_style: bool,
    },
}

#[derive(Clone)]
pub(crate) enum Client {
    Ec2(aws_sdk_ec2::Client),
    S3(aws_sdk_s3::Client),
    AutoScaling(aws_sdk_autoscaling::Client),
    CloudTrail(aws_sdk_cloudtrail::Client),
    CloudWatch(aws_sdk_cloudwatch::Client),
    DynamoDb(aws_sdk_dynamodb::Client),
}

macro_rules! client_accessor {
    ($(#[$doc:meta])* $name:ident, $variant:ident, $sdk:ident) => {
        $(#[$doc])*
        pub(crate) async fn $name(&self) -> $sdk::Client {
            match self {
                Self::Ambient(lazy) => {
                    match lazy.get(|c| Client::$variant($sdk::Client::new(c))).await {
                        Client::$variant(c) => c,
                        _ => unreachable!(concat!(
                            "the ",
                            stringify!($name),
                            " cell only ever holds its own client"
                        )),
                    }
                }
                Self::Explicit { config, .. } => $sdk::Client::new(config),
            }
        }
    };
}

impl ClientSource {
    client_accessor!(autoscaling, AutoScaling, aws_sdk_autoscaling);
    client_accessor!(dynamodb, DynamoDb, aws_sdk_dynamodb);
    client_accessor!(ec2, Ec2, aws_sdk_ec2);
    client_accessor!(cloudtrail, CloudTrail, aws_sdk_cloudtrail);
    client_accessor!(cloudwatch, CloudWatch, aws_sdk_cloudwatch);

    pub(crate) async fn s3(&self) -> aws_sdk_s3::Client {
        match self {
            Self::Ambient(lazy) => match lazy.get(|c| Client::S3(aws_sdk_s3::Client::new(c))).await
            {
                Client::S3(c) => c,
                _ => unreachable!("an s3 cell only ever holds an s3 client"),
            },
            Self::Explicit { config, path_style } => aws_sdk_s3::Client::from_conf(
                aws_sdk_s3::config::Builder::from(&**config)
                    .force_path_style(*path_style)
                    .build(),
            ),
        }
    }

    pub(crate) fn ambient() -> Self {
        Self::Ambient(Rc::new(LazyClient::new()))
    }
}

pub fn register(lua: &Lua) -> LuaResult<()> {
    let globals = lua.globals();
    let aws: Table = match globals.raw_get("aws")? {
        Value::Table(existing) => existing,
        _ => {
            let created = lua.create_table()?;
            globals.raw_set("aws", created.clone())?;
            created
        }
    };

    aws.raw_set("ec2", ec2::module(lua, ClientSource::ambient())?)?;
    aws.raw_set("s3", s3::module(lua, ClientSource::ambient())?)?;
    aws.raw_set(
        "autoscaling",
        autoscaling::module(lua, ClientSource::ambient())?,
    )?;
    aws.raw_set(
        "cloudtrail",
        cloudtrail::module(lua, ClientSource::ambient())?,
    )?;
    aws.raw_set(
        "cloudwatch",
        cloudwatch::module(lua, ClientSource::ambient())?,
    )?;
    aws.raw_set("dynamodb", dynamodb::module(lua, ClientSource::ambient())?)?;
    aws.raw_set("config", config::function(lua)?)?;
    Ok(())
}

pub(crate) fn set_opt<V: mlua::IntoLua>(t: &Table, key: &str, v: Option<V>) -> LuaResult<()> {
    if let Some(v) = v {
        t.raw_set(key, v)?;
    }
    Ok(())
}

pub(crate) fn bool_arg(call: &str, method: &str, value: Option<Value>) -> LuaResult<bool> {
    match value {
        None | Some(Value::Nil) => Ok(true),
        Some(v) => strict_bool(call, &format!("'{method}'"), &v),
    }
}

pub(crate) fn sdk_err(call: &str, e: impl Into<BoxError>) -> mlua::Error {
    err_in(call, format_error_chain(&e.into()))
}

pub(crate) trait StatefulBuilder: UserData + 'static {
    type State;
    fn state(&self) -> &Arc<Mutex<Self::State>>;

    fn update(ud: AnyUserData, f: impl FnOnce(&mut Self::State)) -> LuaResult<AnyUserData> {
        f(&mut ud.borrow::<Self>()?.state().lock().unwrap());
        Ok(ud)
    }
}

macro_rules! stateful {
    ($builder:ty, $state:ty) => {
        impl $crate::scripting::aws::StatefulBuilder for $builder {
            type State = $state;
            fn state(&self) -> &std::sync::Arc<std::sync::Mutex<$state>> {
                &self.state
            }
        }
    };
}
pub(crate) use stateful;

pub(crate) fn tag_map_entries(
    who: &str,
    t: &Table,
    seq_len: usize,
) -> LuaResult<Vec<(String, String)>> {
    let mut out = Vec::new();
    for pair in t.pairs::<Value, Value>() {
        let (k, v) = pair?;

        let numeric = match &k {
            Value::Integer(i) => Some(*i as f64),
            Value::Number(n) => Some(*n),
            _ => None,
        };
        if let Some(n) = numeric
            && n >= 1.0
            && n <= seq_len as f64
        {
            continue;
        }
        let key = match k {
            Value::String(s) => s.to_str()?.to_string(),
            other => {
                return Err(err_in(
                    who,
                    format!("tag keys must be strings, got {}", other.type_name()),
                ));
            }
        };
        let value = match v {
            Value::String(s) => s.to_str()?.to_string(),
            Value::Integer(i) => i.to_string(),
            Value::Number(n) => n.to_string(),
            Value::Boolean(b) => b.to_string(),
            other => {
                return Err(err_in(
                    who,
                    format!(
                        "tag value for {key:?} must be a string, got {}",
                        other.type_name()
                    ),
                ));
            }
        };
        out.push((key, value));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdk_err_prefixes_the_call_and_keeps_the_chain() {
        #[derive(Debug)]
        struct Outer(std::io::Error);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("dispatch failure")
            }
        }
        impl StdError for Outer {
            fn source(&self) -> Option<&(dyn StdError + 'static)> {
                Some(&self.0)
            }
        }
        let e = sdk_err(
            "list_buckets",
            Outer(std::io::Error::other("no credentials")),
        );
        assert!(
            e.to_string()
                .ends_with("list_buckets: dispatch failure: no credentials"),
            "{e}"
        );
    }

    #[test]
    fn string_list_rejects_empty_and_blank() {
        let lua = Lua::new();
        let empty = Value::Table(lua.create_table().unwrap());
        assert!(
            string_list("f", empty)
                .unwrap_err()
                .to_string()
                .contains("f: expected at least one")
        );
        let blank = Value::String(lua.create_string("").unwrap());
        assert!(
            string_list("f", blank)
                .unwrap_err()
                .to_string()
                .contains("empty strings")
        );
        let one = Value::String(lua.create_string("a").unwrap());
        assert_eq!(string_list("f", one).unwrap(), vec!["a"]);
    }

    #[test]
    fn time_arg_takes_numbers_and_rfc3339() {
        let lua = Lua::new();
        let s = Value::String(lua.create_string("2026-01-01T00:00:00Z").unwrap());
        assert_eq!(time_arg("f", "t", &s).unwrap().secs(), 1767225600);
        assert_eq!(time_arg("f", "t", &Value::Integer(5)).unwrap().secs(), 5);
        let bad = Value::String(lua.create_string("nope").unwrap());
        assert!(
            time_arg("f", "t", &bad)
                .unwrap_err()
                .to_string()
                .starts_with("runtime error: f: 't'")
        );
        assert!(time_arg("f", "t", &Value::Nil).is_err());
    }

    #[test]
    fn array_marks_empty_table() {
        let lua = Lua::new();
        let t = array(&lua, lua.create_table().unwrap());
        assert!(t.metatable() == Some(mlua::LuaSerdeExt::array_metatable(&lua)));
    }
}
