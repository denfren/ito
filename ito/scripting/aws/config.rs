use crate::scripting::args::{LuaExt, Methods};
use std::time::Duration;

use aws_sdk_s3::config::ProvideCredentials;
use mlua::{
    AnyUserData, Function, Lua, Result as LuaResult, UserData, UserDataFields, UserDataMethods,
    Value,
};

use super::{ClientSource, autoscaling, cloudtrail, cloudwatch, dynamodb, ec2, err_in, s3};

#[derive(Default, Clone)]
struct ConfigState {
    region: Option<String>,
    profile: Option<String>,
    endpoint_url: Option<String>,
    timeout: Option<Duration>,
    retries: Option<u32>,
    path_style: bool,
}

struct Config {
    state: ConfigState,
}

fn text(name: &str, v: Value) -> LuaResult<String> {
    let ctx = format!("aws.config:{name}");
    match v {
        Value::String(s) => {
            let s = s.to_str()?.to_string();
            if s.is_empty() {
                return Err(err_in(&ctx, "expected a non-empty string"));
            }
            Ok(s)
        }
        other => Err(err_in(
            &ctx,
            format!("expected a string, got {}", other.type_name()),
        )),
    }
}

fn with(lua: &Lua, ud: &AnyUserData, f: impl FnOnce(&mut ConfigState)) -> LuaResult<AnyUserData> {
    let mut state = ud.borrow::<Config>()?.state.clone();
    f(&mut state);
    lua.create_userdata(Config { state })
}

impl UserData for Config {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "config");
        methods.add_function("region", |lua, (ud, v): (AnyUserData, Value)| {
            let v = text("region", v)?;
            with(lua, &ud, |s| s.region = Some(v))
        });

        methods.add_function("profile", |lua, (ud, v): (AnyUserData, Value)| {
            let v = text("profile", v)?;
            with(lua, &ud, |s| s.profile = Some(v))
        });

        methods.add_function("endpoint_url", |lua, (ud, v): (AnyUserData, Value)| {
            let v = text("endpoint_url", v)?;
            with(lua, &ud, |s| s.endpoint_url = Some(v))
        });

        methods.add_function("path_style", |lua, (ud, v): (AnyUserData, Option<bool>)| {
            with(lua, &ud, |s| s.path_style = v.unwrap_or(true))
        });

        methods.add_function("timeout", |lua, (ud, secs): (AnyUserData, f64)| {
            if !(secs.is_finite() && secs > 0.0 && secs < 1e9) {
                return Err(err_in(
                    "aws.config:timeout",
                    format!("expected a positive number of seconds, got {secs}"),
                ));
            }
            with(lua, &ud, |s| {
                s.timeout = Some(Duration::from_secs_f64(secs))
            })
        });

        methods.add_function("retries", |lua, (ud, n): (AnyUserData, Value)| {
            let n = match n {
                Value::Integer(i) => i as f64,
                Value::Number(f) => f,
                other => {
                    return Err(err_in(
                        "aws.config:retries",
                        format!("expected an integer, got {}", other.type_name()),
                    ));
                }
            };
            if !(n.fract() == 0.0 && (1.0..=u32::MAX as f64).contains(&n)) {
                return Err(err_in(
                    "aws.config:retries",
                    format!(
                        "expected an integer of at least 1 (the count includes the \
                         first attempt), got {n}"
                    ),
                ));
            }
            with(lua, &ud, |s| s.retries = Some(n as u32))
        });

        methods.add_async_function("build", |lua, ud: AnyUserData| async move {
            let state = ud.borrow::<Self>()?.state.clone();
            let path_style = state.path_style;
            let sdk_config = load(state)
                .await
                .map_err(|e| err_in("aws.config:build", e))?;
            Client::new(
                &lua,
                ClientSource::Explicit {
                    config: std::rc::Rc::new(sdk_config),
                    path_style,
                },
            )
        });
    }
}

async fn load(state: ConfigState) -> Result<aws_config::SdkConfig, String> {
    let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest());

    if let Some(profile) = &state.profile {
        let region_provider = aws_config::profile::ProfileFileRegionProvider::builder()
            .profile_name(profile.clone())
            .build();
        let region = match &state.region {
            Some(r) => Some(aws_config::Region::new(r.clone())),
            None => aws_config::meta::region::ProvideRegion::region(&region_provider).await,
        };
        let provider_config =
            aws_config::provider_config::ProviderConfig::without_region().with_region(region);
        loader = loader
            .profile_name(profile.clone())
            .credentials_provider(
                aws_config::profile::ProfileFileCredentialsProvider::builder()
                    .configure(&provider_config)
                    .profile_name(profile.clone())
                    .build(),
            )
            .region(region_provider);
    }

    if let Some(region) = state.region {
        loader = loader.region(aws_config::Region::new(region));
    }
    if let Some(url) = state.endpoint_url {
        loader = loader.endpoint_url(url);
    }
    if let Some(timeout) = state.timeout {
        loader = loader.timeout_config(
            aws_config::timeout::TimeoutConfig::builder()
                .operation_timeout(timeout)
                .build(),
        );
    }
    if let Some(attempts) = state.retries {
        loader = loader
            .retry_config(aws_config::retry::RetryConfig::standard().with_max_attempts(attempts));
    }

    let config = loader.load().await;
    if let (Some(profile), Some(creds)) = (&state.profile, config.credentials_provider()) {
        creds.provide_credentials().await.map_err(|e| {
            let e: super::BoxError = e.into();
            format!("profile '{profile}': {}", super::format_error_chain(&e))
        })?;
    }
    Ok(config)
}

struct Client {
    ec2: mlua::Table,
    s3: mlua::Table,
    autoscaling: mlua::Table,
    cloudtrail: mlua::Table,
    cloudwatch: mlua::Table,
    dynamodb: mlua::Table,
}

impl Client {
    fn new(lua: &Lua, source: ClientSource) -> LuaResult<Self> {
        Ok(Self {
            ec2: ec2::module(lua, source.clone())?,
            s3: s3::module(lua, source.clone())?,
            autoscaling: autoscaling::module(lua, source.clone())?,
            cloudtrail: cloudtrail::module(lua, source.clone())?,
            cloudwatch: cloudwatch::module(lua, source.clone())?,
            dynamodb: dynamodb::module(lua, source)?,
        })
    }
}

impl UserData for Client {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("ec2", |_, this| Ok(this.ec2.clone()));
        fields.add_field_method_get("s3", |_, this| Ok(this.s3.clone()));
        fields.add_field_method_get("autoscaling", |_, this| Ok(this.autoscaling.clone()));
        fields.add_field_method_get("cloudtrail", |_, this| Ok(this.cloudtrail.clone()));
        fields.add_field_method_get("cloudwatch", |_, this| Ok(this.cloudwatch.clone()));
        fields.add_field_method_get("dynamodb", |_, this| Ok(this.dynamodb.clone()));
    }
}

pub fn function(lua: &Lua) -> LuaResult<Function> {
    lua.function("aws.config", |_, ()| {
        Ok(Config {
            state: ConfigState::default(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, f)
    }

    fn lua_with_config() -> Lua {
        let lua = Lua::new();
        lua.globals()
            .raw_set("config", function(&lua).unwrap())
            .unwrap();
        lua
    }

    fn state_of(lua: &Lua, src: &str) -> ConfigState {
        let ud: AnyUserData = lua.load(src).eval().unwrap();
        ud.borrow::<Config>().unwrap().state.clone()
    }

    fn err_of(lua: &Lua, src: &str) -> String {
        lua.load(src).eval::<AnyUserData>().unwrap_err().to_string()
    }

    #[test]
    fn builder_methods_chain() {
        let lua = lua_with_config();
        let s = state_of(
            &lua,
            r#"return config():region("eu-central-1"):profile("p")
                :endpoint_url("http://localhost:4566"):timeout(5):retries(2):path_style()"#,
        );
        assert_eq!(s.region.as_deref(), Some("eu-central-1"));
        assert_eq!(s.profile.as_deref(), Some("p"));
        assert_eq!(s.retries, Some(2));
        assert!(s.path_style);
    }

    #[test]
    fn setters_do_not_mutate_the_receiver() {
        let lua = lua_with_config();
        lua.load(
            r#"
            base = config():region("us-east-1")
            a = base:region("eu-west-1")
            b = base:profile("p")
        "#,
        )
        .exec()
        .unwrap();
        let get = |n: &str| {
            let ud: AnyUserData = lua.globals().get(n).unwrap();

            ud.borrow::<Config>().unwrap().state.clone()
        };
        assert_eq!(get("base").region.as_deref(), Some("us-east-1"));
        assert!(get("base").profile.is_none());
        assert_eq!(get("a").region.as_deref(), Some("eu-west-1"));
        assert_eq!(get("b").region.as_deref(), Some("us-east-1"));
        assert_eq!(get("b").profile.as_deref(), Some("p"));
    }

    #[test]
    fn state_records_only_what_was_set() {
        let lua = lua_with_config();
        let state = state_of(&lua, "return config():region('us-east-1')");
        assert_eq!(state.region.as_deref(), Some("us-east-1"));
        assert!(state.profile.is_none());
        assert!(state.endpoint_url.is_none());
        assert!(state.timeout.is_none());
        assert!(state.retries.is_none());
        assert!(!state.path_style);
    }

    #[test]
    fn timeout_takes_fractional_seconds() {
        let lua = lua_with_config();
        let state = state_of(&lua, "return config():timeout(1.5)");
        assert_eq!(state.timeout, Some(Duration::from_millis(1500)));
    }

    #[test]
    fn rejects_non_positive_timeout() {
        let lua = lua_with_config();
        for bad in ["0", "-1", "1e30"] {
            let err = err_of(&lua, &format!("return config():timeout({bad})"));
            assert!(err.contains("aws.config:timeout"), "{err}");
            assert!(err.contains("positive number of seconds"), "{err}");
        }
    }

    #[test]
    fn rejects_bad_retries() {
        let lua = lua_with_config();
        for bad in ["0", "1.5", "-2", "'x'", "nil"] {
            let err = err_of(&lua, &format!("return config():retries({bad})"));
            assert!(err.contains("aws.config:retries"), "{bad}: {err}");
        }
    }

    #[test]
    fn rejects_empty_strings() {
        let lua = lua_with_config();
        for m in ["region", "profile", "endpoint_url"] {
            let err = err_of(&lua, &format!("return config():{m}('')"));
            assert!(err.contains("non-empty"), "{m}: {err}");
        }
    }

    #[test]
    fn load_applies_region_and_endpoint() {
        let state = ConfigState {
            region: Some("ap-south-1".into()),
            endpoint_url: Some("http://localhost:4566".into()),
            ..Default::default()
        };
        let config = block_on(load(state)).unwrap();
        assert_eq!(
            config.region().map(|r| r.to_string()).as_deref(),
            Some("ap-south-1")
        );
        assert_eq!(config.endpoint_url(), Some("http://localhost:4566"));
    }

    #[test]
    fn load_leaves_unset_knobs_to_the_chain() {
        let config = block_on(load(ConfigState::default())).unwrap();
        assert_eq!(config.endpoint_url(), None);
    }

    #[test]
    fn load_raises_on_unknown_profile() {
        let state = ConfigState {
            profile: Some("ito-no-such-profile".into()),
            region: Some("eu-west-1".into()),
            ..Default::default()
        };
        let err = block_on(load(state)).unwrap_err();
        assert!(err.contains("ito-no-such-profile"), "{err}");
    }

    #[test]
    fn client_exposes_service_tables() {
        let lua = Lua::new();
        let config = block_on(load(ConfigState {
            region: Some("eu-west-1".into()),
            ..Default::default()
        }))
        .unwrap();
        let client = Client::new(
            &lua,
            ClientSource::Explicit {
                config: std::rc::Rc::new(config),
                path_style: false,
            },
        )
        .unwrap();
        lua.globals().raw_set("client", client).unwrap();

        lua.load(
            r#"
            assert(type(client.s3) == "table", "s3 must be a table")
            assert(type(client.ec2) == "table", "ec2 must be a table")
            assert(type(client.autoscaling) == "table", "autoscaling must be a table")
            assert(type(client.cloudtrail) == "table", "cloudtrail must be a table")
            assert(type(client.cloudwatch) == "table", "cloudwatch must be a table")
            assert(type(client.dynamodb) == "table", "dynamodb must be a table")
            assert(type(client.dynamodb.describe_table) == "function")
            assert(type(client.dynamodb.list_tables) == "function")
            assert(type(client.dynamodb.set) == "function")
            assert(type(client.s3.list_objects) == "function")
            assert(type(client.ec2.describe_instances) == "function")
            assert(type(client.cloudtrail.lookup_events) == "function")
            assert(type(client.cloudwatch.get_metric_statistics) == "function")
            assert(type(client.cloudwatch.list_metrics) == "function")
        "#,
        )
        .exec()
        .unwrap();
    }
}
