use crate::scripting::args::{LuaExt, Methods};
use aws_sdk_cloudwatch::Client;
use aws_sdk_cloudwatch::types::{
    Datapoint, Dimension, DimensionFilter, Metric, StandardUnit, Statistic,
};
use mlua::{
    AnyUserData, Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value, Variadic,
};
use std::sync::{Arc, Mutex};

use super::{
    ClientSource, StatefulBuilder, array, date_to_string, respond, sdk_err, set_opt, stateful,
};

const STATISTICS: [(&str, Statistic); 5] = [
    ("average", Statistic::Average),
    ("sum", Statistic::Sum),
    ("minimum", Statistic::Minimum),
    ("maximum", Statistic::Maximum),
    ("sample_count", Statistic::SampleCount),
];

#[derive(Default, Clone)]
struct StatisticsState {
    dimensions: Vec<Dimension>,
    start_time: Option<aws_smithy_types::DateTime>,

    end_time: Option<aws_smithy_types::DateTime>,

    statistics: Vec<Statistic>,
    percentiles: Vec<String>,
    unit: Option<StandardUnit>,
}

struct GetMetricStatistics {
    client: Client,
    namespace: String,
    metric_name: String,

    period: i32,
    state: Arc<Mutex<StatisticsState>>,
}

stateful!(GetMetricStatistics, StatisticsState);

#[derive(Default, Clone)]
struct ListMetricsState {
    namespace: Option<String>,
    metric_name: Option<String>,
    dimensions: Vec<DimensionFilter>,
    recently_active: bool,
    max_metrics: Option<usize>,
}

struct ListMetrics {
    client: Client,
    state: Arc<Mutex<ListMetricsState>>,
}

stateful!(ListMetrics, ListMetricsState);

fn push_dimension(ud: &AnyUserData, d: Dimension) -> LuaResult<()> {
    let this = ud.borrow::<GetMetricStatistics>()?;
    let mut state = this.state.lock().unwrap();
    match state.dimensions.iter().find(|e| e.name == d.name) {
        Some(e) if e.value == d.value => Ok(()),
        Some(e) => Err(mlua::Error::runtime(format!(
            "get_metric_statistics: dimension '{}' is already set to '{}', not '{}'",
            d.name.as_deref().unwrap_or(""),
            e.value.as_deref().unwrap_or(""),
            d.value.as_deref().unwrap_or("")
        ))),
        None => {
            state.dimensions.push(d);
            Ok(())
        }
    }
}

const MAX_DATAPOINTS: f64 = 1440.0;

const HIGH_RESOLUTION_PERIODS: [i64; 4] = [1, 5, 10, 30];

fn period_secs(secs: i64) -> LuaResult<i32> {
    let ok = HIGH_RESOLUTION_PERIODS.contains(&secs) || (secs >= 60 && secs % 60 == 0);
    if !ok {
        return Err(mlua::Error::runtime(format!(
            "get_metric_statistics: 'period' must be 1, 5, 10, 30, or a multiple of 60 seconds, got {secs}"
        )));
    }
    i32::try_from(secs).map_err(|_| {
        mlua::Error::runtime(format!(
            "get_metric_statistics: 'period' is too large, got {secs} seconds"
        ))
    })
}

const MIXED_STATS: &str = "get_metric_statistics: statistics (':average()', …) and ':percentile()' cannot be combined; AWS rejects the request";

fn check_range(
    start: aws_smithy_types::DateTime,
    end: aws_smithy_types::DateTime,
    period: i32,
) -> LuaResult<()> {
    let span = end.as_secs_f64() - start.as_secs_f64();
    if span <= 0.0 {
        return Err(mlua::Error::runtime(
            "get_metric_statistics: ':start_time()' must be before ':end_time()'",
        ));
    }
    let points = (span / f64::from(period)).ceil();
    if points > MAX_DATAPOINTS {
        return Err(mlua::Error::runtime(format!(
            "get_metric_statistics: {points} datapoints exceeds the API's cap of 1440; widen the period or narrow the range"
        )));
    }
    Ok(())
}

fn dimension(name: String, value: String) -> Dimension {
    Dimension::builder().name(name).value(value).build()
}

fn dimension_pairs(table: &Table) -> LuaResult<Vec<(String, String)>> {
    let mut pairs = Vec::new();
    for entry in table.pairs::<String, String>() {
        let (name, value) = entry?;
        pairs.push((name, value));
    }
    pairs.sort();
    Ok(pairs)
}

impl UserData for GetMetricStatistics {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "get_metric_statistics");

        methods.add_function(
            "dimension",
            |_, (ud, name, value): (AnyUserData, String, String)| {
                push_dimension(&ud, dimension(name, value))?;
                Ok(ud)
            },
        );

        methods.add_function("dimensions", |_, (ud, table): (AnyUserData, Table)| {
            for (name, value) in dimension_pairs(&table)? {
                push_dimension(&ud, dimension(name, value))?;
            }
            Ok(ud)
        });

        methods.add_function("start_time", |_, (ud, t): (AnyUserData, Value)| {
            let dt = super::time_arg("get_metric_statistics", "start_time", &t)?;
            Self::update(ud, |s| s.start_time = Some(dt))
        });

        methods.add_function("end_time", |_, (ud, t): (AnyUserData, Value)| {
            let dt = super::time_arg("get_metric_statistics", "end_time", &t)?;
            Self::update(ud, |s| s.end_time = Some(dt))
        });

        for (name, statistic) in STATISTICS {
            methods.add_function(name, move |_, ud: AnyUserData| {
                let this = ud.borrow::<Self>()?;
                let mut state = this.state.lock().unwrap();
                if !state.percentiles.is_empty() {
                    return Err(mlua::Error::runtime(MIXED_STATS));
                }
                if !state.statistics.contains(&statistic) {
                    state.statistics.push(statistic.clone());
                }
                drop(state);
                drop(this);
                Ok(ud)
            });
        }

        methods.add_function("percentile", |_, (ud, p): (AnyUserData, String)| {
            let this = ud.borrow::<Self>()?;
            let mut state = this.state.lock().unwrap();
            if !state.statistics.is_empty() {
                return Err(mlua::Error::runtime(MIXED_STATS));
            }
            if !state.percentiles.contains(&p) {
                state.percentiles.push(p);
            }
            drop(state);
            drop(this);
            Ok(ud)
        });

        methods.add_function("unit", |_, (ud, unit): (AnyUserData, String)| {
            if !StandardUnit::values().contains(&unit.as_str()) {
                return Err(mlua::Error::runtime(format!(
                    "get_metric_statistics: unknown unit '{unit}', expected one of {}",
                    StandardUnit::values().join(", ")
                )));
            }
            Self::update(ud, |s| s.unit = Some(StandardUnit::from(unit.as_str())))
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, namespace, metric_name, period, state) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.namespace.clone(),
                    this.metric_name.clone(),
                    this.period,
                    this.state.lock().unwrap().clone(),
                )
            };

            let Some(start_time) = state.start_time else {
                return Err(mlua::Error::runtime(
                    "get_metric_statistics: ':start_time()' is required",
                ));
            };

            let end_time = state
                .end_time
                .unwrap_or_else(|| aws_smithy_types::DateTime::from(std::time::SystemTime::now()));
            check_range(start_time, end_time, period)?;

            let mut req = client
                .get_metric_statistics()
                .namespace(namespace)
                .metric_name(metric_name)
                .period(period)
                .start_time(start_time)
                .end_time(end_time);

            for d in state.dimensions {
                req = req.dimensions(d);
            }

            let statistics = if state.statistics.is_empty() && state.percentiles.is_empty() {
                vec![Statistic::Average]
            } else {
                state.statistics
            };
            for s in statistics {
                req = req.statistics(s);
            }
            for p in state.percentiles {
                req = req.extended_statistics(p);
            }
            if let Some(unit) = state.unit {
                req = req.unit(unit);
            }

            let resp = req
                .send()
                .await
                .map_err(|e| sdk_err("get_metric_statistics", e))?;

            let mut datapoints = resp.datapoints.unwrap_or_default();
            datapoints.sort_by_key(|d| d.timestamp.map(|t| (t.secs(), t.subsec_nanos())));

            let out = lua.create_table()?;
            for (idx, point) in datapoints.into_iter().enumerate() {
                out.raw_set(idx + 1, datapoint_to_table(&lua, point)?)?;
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

impl UserData for ListMetrics {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "list_metrics");
        methods.add_function("namespace", |_, (ud, v): (AnyUserData, String)| {
            Self::update(ud, |s| s.namespace = Some(v))
        });

        methods.add_function("metric_name", |_, (ud, v): (AnyUserData, String)| {
            Self::update(ud, |s| s.metric_name = Some(v))
        });

        methods.add_function(
            "dimension",
            |_, (ud, name, value): (AnyUserData, String, Option<String>)| {
                let mut f = DimensionFilter::builder().name(name);
                if let Some(value) = value {
                    f = f.value(value);
                }
                let f = f.build();
                Self::update(ud, |s| s.dimensions.push(f))
            },
        );

        methods.add_function("dimensions", |_, (ud, table): (AnyUserData, Table)| {
            let mut built = Vec::new();
            for (name, value) in dimension_pairs(&table)? {
                built.push(DimensionFilter::builder().name(name).value(value).build());
            }
            Self::update(ud, |s| s.dimensions.extend(built))
        });

        methods.add_function("recently_active", |_, ud: AnyUserData| {
            Self::update(ud, |s| s.recently_active = true)
        });

        methods.add_function("max_metrics", |_, (ud, n): (AnyUserData, i64)| {
            if n <= 0 {
                return Err(mlua::Error::runtime(format!(
                    "list_metrics: ':max_metrics()' must be positive, got {n}"
                )));
            }
            Self::update(ud, |s| s.max_metrics = Some(n as usize))
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, state) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.state.lock().unwrap().clone())
            };

            let mut req = client.list_metrics();
            if let Some(v) = state.namespace {
                req = req.namespace(v);
            }
            if let Some(v) = state.metric_name {
                req = req.metric_name(v);
            }
            for d in state.dimensions {
                req = req.dimensions(d);
            }
            if state.recently_active {
                req = req.recently_active(aws_sdk_cloudwatch::types::RecentlyActive::Pt3H);
            }

            let out = lua.create_table()?;
            let mut idx = 0;

            let mut truncated = false;
            let mut stream = req.into_paginator().send();
            'pages: while let Some(page) = stream.next().await {
                let page = page.map_err(|e| sdk_err("list_metrics", e))?;
                for metric in page.metrics.unwrap_or_default() {
                    if state.max_metrics.is_some_and(|max| idx >= max) {
                        truncated = true;
                        break 'pages;
                    }
                    idx += 1;
                    out.raw_set(idx, metric_to_table(&lua, metric)?)?;
                }
                if state.max_metrics.is_some_and(|max| idx >= max) && page.next_token.is_some() {
                    truncated = true;
                    break;
                }
            }

            let resp = respond(&lua, true, Value::Table(array(&lua, out)))?;
            if let Some(Value::Table(env)) = resp.iter().next() {
                env.raw_set("truncated", truncated)?;
            }
            Ok(resp)
        });
    }
}

fn datapoint_to_table(lua: &Lua, point: Datapoint) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(
        &t,
        "timestamp",
        point.timestamp.as_ref().and_then(date_to_string),
    )?;
    set_opt(&t, "average", point.average)?;
    set_opt(&t, "sum", point.sum)?;
    set_opt(&t, "minimum", point.minimum)?;
    set_opt(&t, "maximum", point.maximum)?;
    set_opt(&t, "sample_count", point.sample_count)?;
    set_opt(&t, "unit", point.unit.map(|v| v.as_str().to_string()))?;

    let percentiles = lua.create_table()?;
    for (name, value) in point.extended_statistics.unwrap_or_default() {
        percentiles.raw_set(name, value)?;
    }
    t.raw_set("percentiles", percentiles)?;

    Ok(t)
}

fn metric_to_table(lua: &Lua, metric: Metric) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "namespace", metric.namespace)?;
    set_opt(&t, "metric_name", metric.metric_name)?;

    let dimensions = lua.create_table()?;
    let names = lua.create_table()?;
    for (idx, d) in metric
        .dimensions
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        if let (Some(name), Some(value)) = (d.name, d.value) {
            names.raw_set(idx + 1, name.clone())?;
            dimensions.raw_set(name, value)?;
        }
    }
    t.raw_set("dimensions", dimensions)?;
    t.raw_set("dimension_names", array(lua, names))?;

    Ok(t)
}

pub(crate) fn module(lua: &Lua, source: ClientSource) -> LuaResult<Table> {
    let exports = lua.create_table()?;

    let c = source.clone();
    exports.raw_set(
        "get_metric_statistics",
        lua.async_function("aws.cloudwatch.get_metric_statistics",
            move |_, (namespace, metric_name, period): (String, String, Value)| {
                let c = c.clone();
                async move {

                    let secs = crate::scripting::time::parse_delta_value(
                        &period,
                        "get_metric_statistics: 'period'",
                    )?;
                    if secs.fract() != 0.0 {
                        return Err(mlua::Error::runtime(format!(
                            "get_metric_statistics: 'period' must be a whole number of seconds, got {secs}"
                        )));
                    }

                    let period = period_secs(secs as i64)?;
                    Ok(GetMetricStatistics {
                        client: c.cloudwatch().await,
                        namespace,
                        metric_name,
                        period,
                        state: Arc::new(Mutex::new(StatisticsState::default())),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "list_metrics",
        lua.async_function(
            "aws.cloudwatch.list_metrics",
            move |_, args: Variadic<Value>| {
                let c = c.clone();
                async move {
                    let mut state = ListMetricsState::default();

                    let mut args = args.into_iter();
                    if let Some(v) = args.next() {
                        state.namespace = from_optional_string("namespace", v)?;
                    }
                    if let Some(v) = args.next() {
                        state.metric_name = from_optional_string("metric_name", v)?;
                    }
                    Ok(ListMetrics {
                        client: c.cloudwatch().await,
                        state: Arc::new(Mutex::new(state)),
                    })
                }
            },
        )?,
    )?;

    Ok(exports)
}

fn from_optional_string(name: &str, value: Value) -> LuaResult<Option<String>> {
    match value {
        Value::Nil => Ok(None),
        Value::String(s) => Ok(Some(s.to_str()?.to_string())),
        other => Err(mlua::Error::runtime(format!(
            "list_metrics: '{name}' must be a string, got {}",
            other.type_name()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_sdk_config() -> aws_config::SdkConfig {
        aws_config::SdkConfig::builder()
            .behavior_version(aws_config::BehaviorVersion::latest())
            .build()
    }

    fn statistics_builder(lua: &Lua) -> AnyUserData {
        let ud = lua
            .create_userdata(GetMetricStatistics {
                client: Client::new(&test_sdk_config()),
                namespace: "AWS/EC2".into(),
                metric_name: "CPUUtilization".into(),
                period: 300,
                state: Arc::new(Mutex::new(StatisticsState::default())),
            })
            .unwrap();
        lua.globals().raw_set("m", ud.clone()).unwrap();
        ud
    }

    fn state_of(ud: &AnyUserData) -> StatisticsState {
        ud.borrow::<GetMetricStatistics>()
            .unwrap()
            .state
            .lock()
            .unwrap()
            .clone()
    }

    #[test]
    fn accepts_the_periods_the_api_does() {
        for good in [1, 5, 10, 30, 60, 300, 3600] {
            assert!(period_secs(good).is_ok(), "{good} must be accepted");
        }
    }

    #[test]
    fn rejects_periods_the_api_would_not() {
        for bad in [0, -60, 7, 45, 90, 61] {
            let err = period_secs(bad).unwrap_err().to_string();
            assert!(err.contains("must be 1, 5, 10, 30"), "{bad}: {err}");
        }
    }

    #[test]
    fn dimensions_accumulate() {
        let lua = Lua::new();
        let ud = statistics_builder(&lua);

        lua.load(r#"m:dimension("InstanceId", "i-1"):dimension("ImageId", "ami-2")"#)
            .exec()
            .unwrap();

        let dims = state_of(&ud).dimensions;
        assert_eq!(dims.len(), 2);
        assert_eq!(dims[0].name.as_deref(), Some("InstanceId"));
        assert_eq!(dims[0].value.as_deref(), Some("i-1"));
        assert_eq!(dims[1].name.as_deref(), Some("ImageId"));
    }

    #[test]
    fn dimension_map_is_sorted_and_additive() {
        let lua = Lua::new();
        let ud = statistics_builder(&lua);

        lua.load(r#"m:dimension("Zzz", "last"):dimensions({ImageId = "ami-2", AutoScalingGroupName = "web"})"#)
            .exec()
            .unwrap();

        let names: Vec<_> = state_of(&ud)
            .dimensions
            .iter()
            .map(|d| d.name.clone().unwrap())
            .collect();
        assert_eq!(names, ["Zzz", "AutoScalingGroupName", "ImageId"]);
    }

    #[test]
    fn statistics_accumulate_without_duplicates() {
        let lua = Lua::new();
        let ud = statistics_builder(&lua);

        lua.load("m:average():maximum():average()").exec().unwrap();

        assert_eq!(
            state_of(&ud).statistics,
            vec![Statistic::Average, Statistic::Maximum]
        );
    }

    #[test]
    fn percentiles_cannot_mix_with_statistics() {
        let lua = Lua::new();
        let ud = statistics_builder(&lua);
        lua.load(r#"m:percentile("p99"):percentile("p99")"#)
            .exec()
            .unwrap();
        assert_eq!(state_of(&ud).percentiles, vec!["p99"]);
        let err = lua.load("m:average()").exec().unwrap_err().to_string();
        assert!(err.contains("cannot be combined"), "{err}");

        let ud = statistics_builder(&lua);
        lua.load("m:average()").exec().unwrap();
        assert!(lua.load(r#"m:percentile("p99")"#).exec().is_err());
        assert!(state_of(&ud).percentiles.is_empty());
    }

    #[test]
    fn dimensions_dedupe_and_conflict() {
        let lua = Lua::new();
        let ud = statistics_builder(&lua);
        lua.load(r#"m:dimension("A", "1"):dimension("A", "1")"#)
            .exec()
            .unwrap();
        assert_eq!(state_of(&ud).dimensions.len(), 1);
        assert!(lua.load(r#"m:dimension("A", "2")"#).exec().is_err());
    }

    #[test]
    fn unit_is_validated() {
        let lua = Lua::new();
        statistics_builder(&lua);
        lua.load(r#"m:unit("Percent")"#).exec().unwrap();
        let err = lua
            .load(r#"m:unit("Nope")"#)
            .exec()
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown unit"), "{err}");
    }

    #[test]
    fn range_is_checked() {
        use aws_smithy_types::DateTime;
        let t = DateTime::from_secs;
        assert!(check_range(t(0), t(3600), 300).is_ok());
        assert!(check_range(t(100), t(0), 300).is_err());
        assert!(check_range(t(0), t(0), 300).is_err());
        let err = check_range(t(0), t(30 * 86400), 300)
            .unwrap_err()
            .to_string();
        assert!(err.contains("1440"), "{err}");
    }

    #[test]
    fn times_accept_numbers_and_rfc3339() {
        let lua = Lua::new();
        let s = Value::String(lua.create_string("2023-11-14T22:13:20Z").unwrap());
        assert_eq!(
            crate::scripting::aws::time_arg("f", "t", &s)
                .unwrap()
                .secs(),
            1_700_000_000
        );
        assert_eq!(
            crate::scripting::aws::time_arg("f", "t", &Value::Integer(5))
                .unwrap()
                .secs(),
            5
        );
        assert!(crate::scripting::aws::time_arg("f", "t", &Value::Nil).is_err());
    }

    #[test]
    fn list_metrics_nil_positional_is_unset() {
        assert_eq!(from_optional_string("n", Value::Nil).unwrap(), None);
        assert!(from_optional_string("n", Value::Boolean(true)).is_err());
    }

    #[test]
    fn unrequested_statistics_are_absent() {
        let lua = Lua::new();
        let point = Datapoint::builder()
            .timestamp(aws_smithy_types::DateTime::from_secs(1_700_000_000))
            .average(42.5)
            .build();

        let t = datapoint_to_table(&lua, point).unwrap();

        assert_eq!(
            t.get::<String>("timestamp").unwrap(),
            "2023-11-14T22:13:20Z"
        );
        assert_eq!(t.get::<f64>("average").unwrap(), 42.5);
        assert_eq!(t.get::<Value>("sum").unwrap(), Value::Nil);
        assert_eq!(t.get::<Value>("maximum").unwrap(), Value::Nil);
    }

    #[test]
    fn a_zero_reading_is_kept() {
        let lua = Lua::new();
        let point = Datapoint::builder().sum(0.0).build();

        let t = datapoint_to_table(&lua, point).unwrap();

        assert_eq!(t.get::<f64>("sum").unwrap(), 0.0);
    }

    #[test]
    fn percentiles_round_trip_by_name() {
        let lua = Lua::new();
        let point = Datapoint::builder()
            .extended_statistics("p99", 12.5)
            .build();

        let t = datapoint_to_table(&lua, point).unwrap();
        assert_eq!(
            t.get::<Table>("percentiles")
                .unwrap()
                .get::<f64>("p99")
                .unwrap(),
            12.5
        );

        let empty = datapoint_to_table(&lua, Datapoint::builder().build()).unwrap();
        assert_eq!(empty.get::<Table>("percentiles").unwrap().raw_len(), 0);
    }

    #[test]
    fn listed_metric_exposes_map_and_names() {
        let lua = Lua::new();
        let metric = Metric::builder()
            .namespace("CWAgent")
            .metric_name("mem_used_percent")
            .dimensions(Dimension::builder().name("InstanceId").value("i-1").build())
            .dimensions(Dimension::builder().name("ImageId").value("ami-2").build())
            .build();

        let t = metric_to_table(&lua, metric).unwrap();

        assert_eq!(t.get::<String>("namespace").unwrap(), "CWAgent");
        assert_eq!(t.get::<String>("metric_name").unwrap(), "mem_used_percent");

        let dims = t.get::<Table>("dimensions").unwrap();
        assert_eq!(dims.get::<String>("InstanceId").unwrap(), "i-1");
        assert_eq!(dims.get::<String>("ImageId").unwrap(), "ami-2");

        let names = t.get::<Table>("dimension_names").unwrap();
        assert_eq!(names.raw_len(), 2);
        assert_eq!(names.get::<String>(1).unwrap(), "InstanceId");
        assert_eq!(names.get::<String>(2).unwrap(), "ImageId");
    }

    #[test]
    fn metric_without_dimensions_has_empty_tables() {
        let lua = Lua::new();
        let t = metric_to_table(&lua, Metric::builder().metric_name("m").build()).unwrap();

        assert_eq!(t.get::<Table>("dimension_names").unwrap().raw_len(), 0);
        assert!(t.get::<Table>("dimensions").is_ok());
    }

    #[test]
    fn empty_lists_are_array_marked() {
        let lua = Lua::new();
        let t = metric_to_table(&lua, Metric::builder().build()).unwrap();
        let names: Table = t.raw_get("dimension_names").unwrap();
        assert!(names.metatable() == Some(mlua::LuaSerdeExt::array_metatable(&lua)));
    }
}
