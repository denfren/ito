use crate::scripting::args::{LuaExt, Methods};
use std::time::Duration;

use aws_sdk_autoscaling::Client;
use aws_sdk_autoscaling::types::{
    AutoScalingGroup, AutoScalingInstanceDetails, DesiredConfiguration, Instance, InstanceRefresh,
    InstanceRefreshStatus, LaunchTemplateSpecification, RefreshPreferences, RefreshStrategy,
};
use mlua::{
    AnyUserData, Lua, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods, Value,
};
use std::sync::{Arc, Mutex};

use super::{
    BoxError, ClientSource, StatefulBuilder, array, bool_arg, date_to_string, respond, sdk_err,
    set_opt, stateful, tag_map_entries, value_to_string_list,
};

fn list_arg(call: &str, what: &str, value: Value) -> LuaResult<Vec<String>> {
    let list = value_to_string_list(value)
        .map_err(|e| mlua::Error::runtime(format!("{call}: {what}: {e}")))?;
    Ok(list)
}

fn group_arg(call: &str, group: String) -> LuaResult<String> {
    if group.is_empty() {
        return Err(mlua::Error::runtime(format!(
            "{call}: expected an Auto Scaling group name, got an empty string"
        )));
    }
    Ok(group)
}

fn launch_template_arg(call: &str, value: Value) -> LuaResult<LaunchTemplateSpecification> {
    let Value::Table(t) = value else {
        return Err(mlua::Error::runtime(format!(
            "{call}: ':launch_template()' expects {{name = .., version = ..}}, got {}",
            value.type_name()
        )));
    };
    let field = |k: &str| -> LuaResult<Option<String>> {
        match t.get::<Value>(k)? {
            Value::Nil => Ok(None),
            Value::String(s) => Ok(Some(s.to_str()?.to_string())),
            Value::Integer(i) => Ok(Some(i.to_string())),
            other => Err(mlua::Error::runtime(format!(
                "{call}: launch_template '{k}' must be a string, got {}",
                other.type_name()
            ))),
        }
    };
    let (id, name, version) = (field("id")?, field("name")?, field("version")?);
    if id.is_some() == name.is_some() {
        return Err(mlua::Error::runtime(format!(
            "{call}: ':launch_template()' needs exactly one of 'id' or 'name'"
        )));
    }
    Ok(LaunchTemplateSpecification::builder()
        .set_launch_template_id(id)
        .set_launch_template_name(name)
        .set_version(version)
        .build())
}

fn launch_template_to_table(lua: &Lua, lt: LaunchTemplateSpecification) -> LuaResult<Table> {
    let t = lua.create_table()?;
    set_opt(&t, "id", lt.launch_template_id)?;
    set_opt(&t, "name", lt.launch_template_name)?;
    set_opt(&t, "version", lt.version)?;
    Ok(t)
}

fn is_terminal(status: &InstanceRefreshStatus) -> bool {
    matches!(
        status,
        InstanceRefreshStatus::Successful
            | InstanceRefreshStatus::Failed
            | InstanceRefreshStatus::Cancelled
            | InstanceRefreshStatus::RollbackSuccessful
            | InstanceRefreshStatus::RollbackFailed
    ) || !InstanceRefreshStatus::values().contains(&status.as_str())
}

#[derive(Default, Clone)]
struct DescribeGroupsState {
    names: Vec<String>,
    filters: Vec<(String, Vec<String>)>,
}

struct DescribeGroups {
    client: Client,
    state: Arc<Mutex<DescribeGroupsState>>,
}

stateful!(DescribeGroups, DescribeGroupsState);

impl UserData for DescribeGroups {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "describe_groups");
        methods.add_function("name", |_, (ud, names): (AnyUserData, Value)| {
            let names = list_arg("describe_groups", "':name()'", names)?;
            Self::update(ud, |s| s.names.extend(names))
        });

        methods.add_function(
            "tag",
            |_, (ud, key, values): (AnyUserData, String, Value)| {
                let values = list_arg("describe_groups", "':tag()' values", values)?;
                push_filter(&ud, format!("tag:{key}"), values)?;
                Ok(ud)
            },
        );

        methods.add_function("tag_key", |_, (ud, keys): (AnyUserData, Value)| {
            let keys = list_arg("describe_groups", "':tag_key()'", keys)?;
            push_filter(&ud, "tag-key".to_string(), keys)?;
            Ok(ud)
        });

        methods.add_function(
            "filter",
            |_, (ud, name, values): (AnyUserData, String, Value)| {
                let values = list_arg("describe_groups", "':filter()' values", values)?;
                push_filter(&ud, name, values)?;
                Ok(ud)
            },
        );

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, state) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.state.lock().unwrap().clone())
            };

            let mut req = client.describe_auto_scaling_groups();
            if !state.names.is_empty() {
                req = req.set_auto_scaling_group_names(Some(state.names));
            }
            for (name, values) in state.filters {
                req = req.filters(
                    aws_sdk_autoscaling::types::Filter::builder()
                        .name(name)
                        .set_values(Some(values))
                        .build(),
                );
            }

            let out = lua.create_table()?;
            let mut idx = 0;
            let mut stream = req.into_paginator().items().send();
            while let Some(group) = stream.next().await {
                let group = group.map_err(|e| sdk_err("describe_groups", e))?;
                idx += 1;
                out.raw_set(idx, group_to_table(&lua, group)?)?;
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

fn push_filter(ud: &AnyUserData, name: String, values: Vec<String>) -> LuaResult<()> {
    ud.borrow::<DescribeGroups>()?
        .state
        .lock()
        .unwrap()
        .filters
        .push((name, values));
    Ok(())
}

fn group_to_table(lua: &Lua, group: AutoScalingGroup) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "name", group.auto_scaling_group_name)?;
    set_opt(&t, "arn", group.auto_scaling_group_arn)?;
    set_opt(&t, "min_size", group.min_size)?;
    set_opt(&t, "max_size", group.max_size)?;
    set_opt(&t, "desired_capacity", group.desired_capacity)?;
    set_opt(&t, "health_check_type", group.health_check_type)?;
    set_opt(
        &t,
        "health_check_grace_period",
        group.health_check_grace_period,
    )?;
    set_opt(&t, "default_cooldown", group.default_cooldown)?;
    set_opt(
        &t,
        "launch_configuration_name",
        group.launch_configuration_name,
    )?;
    set_opt(&t, "vpc_zone_identifier", group.vpc_zone_identifier)?;
    set_opt(&t, "status", group.status)?;
    set_opt(
        &t,
        "new_instances_protected_from_scale_in",
        group.new_instances_protected_from_scale_in,
    )?;
    set_opt(
        &t,
        "created_time",
        group.created_time.as_ref().and_then(date_to_string),
    )?;

    let lt = group.launch_template.or_else(|| {
        group
            .mixed_instances_policy
            .and_then(|p| p.launch_template)
            .and_then(|l| l.launch_template_specification)
    });
    if let Some(lt) = lt {
        t.raw_set("launch_template", launch_template_to_table(lua, lt)?)?;
    }
    set_opt(&t, "capacity_rebalance", group.capacity_rebalance)?;
    set_opt(&t, "placement_group", group.placement_group)?;
    set_opt(&t, "max_instance_lifetime", group.max_instance_lifetime)?;
    set_opt(&t, "default_instance_warmup", group.default_instance_warmup)?;
    set_opt(&t, "service_linked_role_arn", group.service_linked_role_arn)?;
    for (field, list) in [
        ("load_balancer_names", group.load_balancer_names),
        ("termination_policies", group.termination_policies),
    ] {
        let l = lua.create_table()?;
        for (i, v) in list.unwrap_or_default().into_iter().enumerate() {
            l.raw_set(i + 1, v)?;
        }
        t.raw_set(field, array(lua, l))?;
    }
    let suspended = lua.create_table()?;
    for (i, p) in group
        .suspended_processes
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.process_name)
        .enumerate()
    {
        suspended.raw_set(i + 1, p)?;
    }
    t.raw_set("suspended_processes", array(lua, suspended))?;

    let azs = lua.create_table()?;
    for (idx, az) in group
        .availability_zones
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        azs.raw_set(idx + 1, az)?;
    }
    t.raw_set("availability_zones", array(lua, azs))?;

    let tg = lua.create_table()?;
    for (idx, arn) in group
        .target_group_arns
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        tg.raw_set(idx + 1, arn)?;
    }
    t.raw_set("target_group_arns", array(lua, tg))?;

    let tags = lua.create_table()?;
    let details = lua.create_table()?;
    let mut idx = 0;
    for tag in group.tags.unwrap_or_default() {
        let Some(key) = tag.key else { continue };
        if let Some(value) = tag.value.clone() {
            tags.raw_set(key.clone(), value)?;
        }
        let d = lua.create_table()?;
        d.raw_set("key", key)?;
        set_opt(&d, "value", tag.value)?;

        set_opt(&d, "propagate_at_launch", tag.propagate_at_launch)?;
        idx += 1;
        details.raw_set(idx, d)?;
    }
    t.raw_set("tags", tags)?;
    t.raw_set("tag_details", array(lua, details))?;

    let instances = lua.create_table()?;
    for (idx, instance) in group.instances.unwrap_or_default().into_iter().enumerate() {
        instances.raw_set(idx + 1, member_to_table(lua, instance)?)?;
    }
    t.raw_set("instances", array(lua, instances))?;

    Ok(t)
}

fn member_to_table(lua: &Lua, instance: Instance) -> LuaResult<Table> {
    let t = lua.create_table()?;
    set_opt(&t, "instance_id", instance.instance_id)?;
    set_opt(&t, "instance_type", instance.instance_type)?;
    set_opt(&t, "availability_zone", instance.availability_zone)?;
    set_opt(
        &t,
        "lifecycle_state",
        instance.lifecycle_state.map(|v| v.as_str().to_string()),
    )?;
    set_opt(&t, "health_status", instance.health_status)?;
    set_opt(&t, "image_id", instance.image_id)?;
    set_opt(
        &t,
        "protected_from_scale_in",
        instance.protected_from_scale_in,
    )?;
    set_opt(
        &t,
        "launch_configuration_name",
        instance.launch_configuration_name,
    )?;
    if let Some(lt) = instance.launch_template {
        t.raw_set("launch_template", launch_template_to_table(lua, lt)?)?;
    }
    Ok(t)
}

struct DescribeInstances {
    client: Client,
    ids: Arc<Mutex<Vec<String>>>,
}

impl UserData for DescribeInstances {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "describe_instances");
        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, ids) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.ids.lock().unwrap().clone())
            };

            let chunks: Vec<Vec<String>> = if ids.is_empty() {
                vec![Vec::new()]
            } else {
                ids.chunks(50).map(<[String]>::to_vec).collect()
            };

            let out = lua.create_table()?;
            let mut idx = 0;
            for chunk in chunks {
                let mut req = client.describe_auto_scaling_instances();
                if !chunk.is_empty() {
                    req = req.set_instance_ids(Some(chunk));
                }
                let mut stream = req.into_paginator().items().send();
                while let Some(details) = stream.next().await {
                    let details = details.map_err(|e| sdk_err("describe_instances", e))?;
                    idx += 1;
                    out.raw_set(idx, instance_details_to_table(&lua, details)?)?;
                }
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

fn instance_details_to_table(lua: &Lua, d: AutoScalingInstanceDetails) -> LuaResult<Table> {
    let t = lua.create_table()?;
    set_opt(&t, "instance_id", d.instance_id)?;
    set_opt(&t, "instance_type", d.instance_type)?;

    set_opt(&t, "group_name", d.auto_scaling_group_name)?;
    set_opt(&t, "availability_zone", d.availability_zone)?;
    set_opt(&t, "lifecycle_state", d.lifecycle_state)?;
    set_opt(&t, "health_status", d.health_status)?;
    set_opt(&t, "image_id", d.image_id)?;
    set_opt(&t, "protected_from_scale_in", d.protected_from_scale_in)?;
    set_opt(&t, "launch_configuration_name", d.launch_configuration_name)?;
    if let Some(lt) = d.launch_template {
        t.raw_set("launch_template", launch_template_to_table(lua, lt)?)?;
    }
    Ok(t)
}

struct SetDesiredCapacity {
    client: Client,
    group: String,
    capacity: i32,
    honor_cooldown: Arc<Mutex<bool>>,
}

impl UserData for SetDesiredCapacity {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "set_desired_capacity");

        methods.add_function(
            "honor_cooldown",
            |_, (ud, on): (AnyUserData, Option<Value>)| {
                let on = bool_arg("set_desired_capacity", ":honor_cooldown()", on)?;
                *ud.borrow::<Self>()?.honor_cooldown.lock().unwrap() = on;
                Ok(ud)
            },
        );

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, group, capacity, honor_cooldown) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.group.clone(),
                    this.capacity,
                    *this.honor_cooldown.lock().unwrap(),
                )
            };

            client
                .set_desired_capacity()
                .auto_scaling_group_name(group)
                .desired_capacity(capacity)
                .honor_cooldown(honor_cooldown)
                .send()
                .await
                .map_err(|e| sdk_err("set_desired_capacity", e))?;

            respond(&lua, true, Value::Nil)
        });
    }
}

#[derive(Default, Clone, PartialEq)]
struct UpdateGroupState {
    launch_template: Option<LaunchTemplateSpecification>,
    min_size: Option<i32>,
    max_size: Option<i32>,
    desired_capacity: Option<i32>,
    health_check_grace_period: Option<i32>,
    default_cooldown: Option<i32>,
}

struct UpdateGroup {
    client: Client,
    group: String,
    state: Arc<Mutex<UpdateGroupState>>,
}

stateful!(UpdateGroup, UpdateGroupState);

impl UserData for UpdateGroup {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "update_group");
        methods.add_function("min_size", |_, (ud, v): (AnyUserData, i32)| {
            Self::update(ud, |s| s.min_size = Some(v))
        });

        methods.add_function("max_size", |_, (ud, v): (AnyUserData, i32)| {
            Self::update(ud, |s| s.max_size = Some(v))
        });

        methods.add_function("desired_capacity", |_, (ud, v): (AnyUserData, i32)| {
            Self::update(ud, |s| s.desired_capacity = Some(v))
        });

        methods.add_function(
            "health_check_grace_period",
            |_, (ud, v): (AnyUserData, i32)| {
                Self::update(ud, |s| s.health_check_grace_period = Some(v))
            },
        );

        methods.add_function("default_cooldown", |_, (ud, v): (AnyUserData, i32)| {
            Self::update(ud, |s| s.default_cooldown = Some(v))
        });

        methods.add_function("launch_template", |_, (ud, v): (AnyUserData, Value)| {
            let lt = launch_template_arg("update_group", v)?;
            Self::update(ud, |s| s.launch_template = Some(lt))
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, group, state) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.group.clone(),
                    this.state.lock().unwrap().clone(),
                )
            };

            if state == UpdateGroupState::default() {
                return Err(mlua::Error::runtime(
                    "update_group: set at least one of ':min_size()', ':max_size()', \
                     ':desired_capacity()', ':health_check_grace_period()' or \
                     ':default_cooldown()' or ':launch_template()'",
                ));
            }

            let mut req = client
                .update_auto_scaling_group()
                .auto_scaling_group_name(group);
            if let Some(lt) = state.launch_template {
                req = req.launch_template(lt);
            }
            if let Some(v) = state.min_size {
                req = req.min_size(v);
            }
            if let Some(v) = state.max_size {
                req = req.max_size(v);
            }
            if let Some(v) = state.desired_capacity {
                req = req.desired_capacity(v);
            }
            if let Some(v) = state.health_check_grace_period {
                req = req.health_check_grace_period(v);
            }
            if let Some(v) = state.default_cooldown {
                req = req.default_cooldown(v);
            }

            req.send().await.map_err(|e| sdk_err("update_group", e))?;

            respond(&lua, true, Value::Nil)
        });
    }
}

const POLL_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Default, Clone)]
struct StartRefreshState {
    min_healthy_percentage: Option<i32>,
    max_healthy_percentage: Option<i32>,
    instance_warmup: Option<i32>,
    skip_matching: Option<bool>,
    auto_rollback: Option<bool>,
    strategy: Option<String>,
    launch_template: Option<LaunchTemplateSpecification>,
    wait: bool,
}

fn ranged(method: &str, v: i32, lo: i32, hi: i32) -> LuaResult<i32> {
    if !(lo..=hi).contains(&v) {
        return Err(mlua::Error::runtime(format!(
            "start_instance_refresh: '{method}' must be between {lo} and {hi}, got {v}"
        )));
    }
    Ok(v)
}

const POLL_RETRIES: u32 = 3;

async fn wait_refresh(
    lua: &Lua,
    call: &str,
    client: &Client,
    group: &str,
    refresh_id: &str,
    is_ok: impl Fn(&InstanceRefreshStatus) -> bool,
) -> LuaResult<MultiValue> {
    let mut failures = 0;
    loop {
        let polled = client
            .describe_instance_refreshes()
            .auto_scaling_group_name(group)
            .instance_refresh_ids(refresh_id)
            .send()
            .await;
        let page = match polled {
            Ok(p) => {
                failures = 0;
                Some(p)
            }
            Err(e) => {
                failures += 1;
                if failures >= POLL_RETRIES {
                    return Err(sdk_err(call, e));
                }
                None
            }
        };

        if let Some(page) = page {
            let Some(refresh) = page
                .instance_refreshes
                .unwrap_or_default()
                .into_iter()
                .next()
            else {
                return Err(mlua::Error::runtime(format!(
                    "{call}: refresh '{refresh_id}' on '{group}' disappeared while waiting"
                )));
            };
            if let Some(status) = refresh.status.as_ref().filter(|s| is_terminal(s)) {
                let ok = is_ok(status);
                let t = refresh_to_table(lua, refresh)?;
                return respond(lua, ok, Value::Table(t));
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

struct StartRefresh {
    client: Client,
    group: String,
    state: Arc<Mutex<StartRefreshState>>,
}

stateful!(StartRefresh, StartRefreshState);

impl UserData for StartRefresh {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "start_instance_refresh");
        methods.add_function(
            "min_healthy_percentage",
            |_, (ud, v): (AnyUserData, i32)| {
                let v = ranged(":min_healthy_percentage()", v, 0, 100)?;
                Self::update(ud, |s| s.min_healthy_percentage = Some(v))
            },
        );

        methods.add_function(
            "max_healthy_percentage",
            |_, (ud, v): (AnyUserData, i32)| {
                let v = ranged(":max_healthy_percentage()", v, 100, 200)?;
                Self::update(ud, |s| s.max_healthy_percentage = Some(v))
            },
        );

        methods.add_function("instance_warmup", |_, (ud, v): (AnyUserData, i32)| {
            let v = ranged(":instance_warmup()", v, 0, i32::MAX)?;
            Self::update(ud, |s| s.instance_warmup = Some(v))
        });

        methods.add_function(
            "skip_matching",
            |_, (ud, on): (AnyUserData, Option<Value>)| {
                let on = bool_arg("start_instance_refresh", ":skip_matching()", on)?;
                Self::update(ud, |s| s.skip_matching = Some(on))
            },
        );

        methods.add_function(
            "auto_rollback",
            |_, (ud, on): (AnyUserData, Option<Value>)| {
                let on = bool_arg("start_instance_refresh", ":auto_rollback()", on)?;
                Self::update(ud, |s| s.auto_rollback = Some(on))
            },
        );

        methods.add_function("strategy", |_, (ud, v): (AnyUserData, String)| {
            if !RefreshStrategy::values().contains(&v.as_str()) {
                return Err(mlua::Error::runtime(format!(
                    "start_instance_refresh: unknown strategy '{v}', expected one of {}",
                    RefreshStrategy::values().join(", ")
                )));
            }
            Self::update(ud, |s| s.strategy = Some(v))
        });

        methods.add_function("launch_template", |_, (ud, v): (AnyUserData, Value)| {
            let lt = launch_template_arg("start_instance_refresh", v)?;
            Self::update(ud, |s| s.launch_template = Some(lt))
        });

        methods.add_function("wait", |_, (ud, on): (AnyUserData, Option<Value>)| {
            let on = bool_arg("start_instance_refresh", ":wait()", on)?;
            Self::update(ud, |s| s.wait = on)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, group, state) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.group.clone(),
                    this.state.lock().unwrap().clone(),
                )
            };

            let mut req = client
                .start_instance_refresh()
                .auto_scaling_group_name(&group);

            if state.min_healthy_percentage.is_some()
                || state.max_healthy_percentage.is_some()
                || state.instance_warmup.is_some()
                || state.skip_matching.is_some()
                || state.auto_rollback.is_some()
            {
                req = req.preferences(
                    RefreshPreferences::builder()
                        .set_min_healthy_percentage(state.min_healthy_percentage)
                        .set_max_healthy_percentage(state.max_healthy_percentage)
                        .set_instance_warmup(state.instance_warmup)
                        .set_skip_matching(state.skip_matching)
                        .set_auto_rollback(state.auto_rollback)
                        .build(),
                );
            }

            if let Some(s) = &state.strategy {
                req = req.strategy(RefreshStrategy::from(s.as_str()));
            }
            if let Some(lt) = state.launch_template {
                req = req.desired_configuration(
                    DesiredConfiguration::builder().launch_template(lt).build(),
                );
            }

            let out = req
                .send()
                .await
                .map_err(|e| sdk_err("start_instance_refresh", e))?;
            let refresh_id = out.instance_refresh_id.unwrap_or_default();

            if !state.wait {
                let t = lua.create_table()?;
                t.raw_set("instance_refresh_id", refresh_id)?;
                return respond(&lua, true, Value::Table(t));
            }

            wait_refresh(
                &lua,
                "start_instance_refresh",
                &client,
                &group,
                &refresh_id,
                |s| {
                    matches!(
                        s,
                        InstanceRefreshStatus::Successful
                            | InstanceRefreshStatus::RollbackSuccessful
                    )
                },
            )
            .await
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RefreshAction {
    Cancel,
    Rollback,
}

impl RefreshAction {
    fn name(self) -> &'static str {
        match self {
            Self::Cancel => "cancel_instance_refresh",
            Self::Rollback => "rollback_instance_refresh",
        }
    }
}

struct RefreshControl {
    client: Client,
    action: RefreshAction,
    group: String,
    wait: Arc<Mutex<bool>>,
}

impl UserData for RefreshControl {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "refresh");

        methods.add_function("wait", |_, (ud, on): (AnyUserData, Option<Value>)| {
            let this = ud.borrow::<Self>()?;
            let on = bool_arg(this.action.name(), ":wait()", on)?;
            *this.wait.lock().unwrap() = on;
            drop(this);
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, action, group, wait) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.action,
                    this.group.clone(),
                    *this.wait.lock().unwrap(),
                )
            };

            let named = |e: BoxError| sdk_err(action.name(), e);

            let refresh_id = match action {
                RefreshAction::Cancel => {
                    client
                        .cancel_instance_refresh()
                        .auto_scaling_group_name(&group)
                        .send()
                        .await
                        .map_err(|e| named(BoxError::from(e)))?
                        .instance_refresh_id
                }
                RefreshAction::Rollback => {
                    client
                        .rollback_instance_refresh()
                        .auto_scaling_group_name(&group)
                        .send()
                        .await
                        .map_err(|e| named(BoxError::from(e)))?
                        .instance_refresh_id
                }
            };

            if wait && let Some(id) = &refresh_id {
                return wait_refresh(&lua, action.name(), &client, &group, id, |s| match action {
                    RefreshAction::Cancel => matches!(s, InstanceRefreshStatus::Cancelled),
                    RefreshAction::Rollback => {
                        matches!(s, InstanceRefreshStatus::RollbackSuccessful)
                    }
                })
                .await;
            }

            let t = lua.create_table()?;
            set_opt(&t, "instance_refresh_id", refresh_id)?;
            respond(&lua, true, Value::Table(t))
        });
    }
}

struct DescribeRefreshes {
    client: Client,
    group: String,
    ids: Arc<Mutex<Vec<String>>>,
}

impl UserData for DescribeRefreshes {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "describe_instance_refreshes");
        methods.add_function("id", |_, (ud, id): (AnyUserData, String)| {
            ud.borrow::<Self>()?.ids.lock().unwrap().push(id);
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, group, ids) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.group.clone(),
                    this.ids.lock().unwrap().clone(),
                )
            };

            let mut req = client
                .describe_instance_refreshes()
                .auto_scaling_group_name(group);
            if !ids.is_empty() {
                req = req.set_instance_refresh_ids(Some(ids));
            }

            let out = lua.create_table()?;
            let mut idx = 0;
            let mut stream = req.into_paginator().send();
            while let Some(page) = stream.next().await {
                let page = page.map_err(|e| sdk_err("describe_instance_refreshes", e))?;
                for refresh in page.instance_refreshes.unwrap_or_default() {
                    idx += 1;
                    out.raw_set(idx, refresh_to_table(&lua, refresh)?)?;
                }
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

fn refresh_to_table(lua: &Lua, refresh: InstanceRefresh) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "instance_refresh_id", refresh.instance_refresh_id)?;
    set_opt(&t, "group_name", refresh.auto_scaling_group_name)?;
    set_opt(&t, "status", refresh.status.map(|v| v.as_str().to_string()))?;
    set_opt(&t, "status_reason", refresh.status_reason)?;
    set_opt(&t, "percentage_complete", refresh.percentage_complete)?;
    set_opt(&t, "instances_to_update", refresh.instances_to_update)?;
    set_opt(
        &t,
        "start_time",
        refresh.start_time.as_ref().and_then(date_to_string),
    )?;
    set_opt(
        &t,
        "end_time",
        refresh.end_time.as_ref().and_then(date_to_string),
    )?;

    if let Some(lt) = refresh
        .desired_configuration
        .and_then(|d| d.launch_template)
    {
        t.raw_set("launch_template", launch_template_to_table(lua, lt)?)?;
    }

    Ok(t)
}

struct DescribeActivities {
    client: Client,
    state: Arc<Mutex<DescribeActivitiesState>>,
}

stateful!(DescribeActivities, DescribeActivitiesState);

#[derive(Default, Clone)]
struct DescribeActivitiesState {
    group: Option<String>,
    activity_ids: Vec<String>,
    include_deleted_groups: bool,
}

impl UserData for DescribeActivities {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "describe_scaling_activities");
        methods.add_function("group", |_, (ud, group): (AnyUserData, String)| {
            Self::update(ud, |s| s.group = Some(group))
        });

        methods.add_function("id", |_, (ud, id): (AnyUserData, String)| {
            Self::update(ud, |s| s.activity_ids.push(id))
        });

        methods.add_function("ids", |_, (ud, ids): (AnyUserData, Value)| {
            let ids = list_arg("describe_scaling_activities", "':ids()'", ids)?;
            Self::update(ud, |s| s.activity_ids.extend(ids))
        });

        methods.add_function(
            "include_deleted_groups",
            |_, (ud, on): (AnyUserData, Option<Value>)| {
                let on = bool_arg(
                    "describe_scaling_activities",
                    ":include_deleted_groups()",
                    on,
                )?;
                Self::update(ud, |s| s.include_deleted_groups = on)
            },
        );

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, state) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.state.lock().unwrap().clone())
            };

            let mut req = client.describe_scaling_activities();
            if let Some(group) = state.group {
                req = req.auto_scaling_group_name(group);
            }
            if !state.activity_ids.is_empty() {
                req = req.set_activity_ids(Some(state.activity_ids));
            }
            if state.include_deleted_groups {
                req = req.include_deleted_groups(true);
            }

            let out = lua.create_table()?;
            let mut idx = 0;
            let mut stream = req.into_paginator().items().send();
            while let Some(activity) = stream.next().await {
                let activity = activity.map_err(|e| sdk_err("describe_scaling_activities", e))?;
                idx += 1;
                out.raw_set(idx, activity_to_table(&lua, activity)?)?;
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

fn activity_to_table(
    lua: &Lua,
    activity: aws_sdk_autoscaling::types::Activity,
) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "activity_id", activity.activity_id)?;
    set_opt(&t, "group_name", activity.auto_scaling_group_name)?;
    set_opt(&t, "description", activity.description)?;
    set_opt(&t, "cause", activity.cause)?;
    set_opt(
        &t,
        "status_code",
        activity.status_code.map(|v| v.as_str().to_string()),
    )?;
    set_opt(&t, "status_message", activity.status_message)?;
    set_opt(&t, "progress", activity.progress)?;
    set_opt(&t, "details", activity.details)?;
    set_opt(&t, "group_state", activity.auto_scaling_group_state)?;
    set_opt(
        &t,
        "start_time",
        activity.start_time.as_ref().and_then(date_to_string),
    )?;
    set_opt(
        &t,
        "end_time",
        activity.end_time.as_ref().and_then(date_to_string),
    )?;

    Ok(t)
}

struct DescribePolicies {
    client: Client,
    state: Arc<Mutex<DescribePoliciesState>>,
}

stateful!(DescribePolicies, DescribePoliciesState);

#[derive(Default, Clone)]
struct DescribePoliciesState {
    group: Option<String>,
    policy_names: Vec<String>,
    policy_types: Vec<String>,
}

impl UserData for DescribePolicies {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "describe_policies");
        methods.add_function("group", |_, (ud, group): (AnyUserData, String)| {
            Self::update(ud, |s| s.group = Some(group))
        });

        methods.add_function("name", |_, (ud, names): (AnyUserData, Value)| {
            let names = list_arg("describe_policies", "':name()'", names)?;
            Self::update(ud, |s| s.policy_names.extend(names))
        });

        methods.add_function("policy_type", |_, (ud, types): (AnyUserData, Value)| {
            let types = list_arg("describe_policies", "':policy_type()'", types)?;
            Self::update(ud, |s| s.policy_types.extend(types))
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, state) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.state.lock().unwrap().clone())
            };

            let mut req = client.describe_policies();
            if let Some(group) = state.group {
                req = req.auto_scaling_group_name(group);
            }
            if !state.policy_names.is_empty() {
                req = req.set_policy_names(Some(state.policy_names));
            }
            if !state.policy_types.is_empty() {
                req = req.set_policy_types(Some(state.policy_types));
            }

            let out = lua.create_table()?;
            let mut idx = 0;
            let mut stream = req.into_paginator().items().send();
            while let Some(policy) = stream.next().await {
                let policy = policy.map_err(|e| sdk_err("describe_policies", e))?;
                idx += 1;
                out.raw_set(idx, policy_to_table(&lua, policy)?)?;
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

fn policy_to_table(
    lua: &Lua,
    policy: aws_sdk_autoscaling::types::ScalingPolicy,
) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "group_name", policy.auto_scaling_group_name)?;
    set_opt(&t, "name", policy.policy_name)?;
    set_opt(&t, "arn", policy.policy_arn)?;
    set_opt(&t, "policy_type", policy.policy_type)?;
    set_opt(&t, "adjustment_type", policy.adjustment_type)?;
    set_opt(&t, "scaling_adjustment", policy.scaling_adjustment)?;
    set_opt(
        &t,
        "min_adjustment_magnitude",
        policy.min_adjustment_magnitude,
    )?;
    set_opt(&t, "cooldown", policy.cooldown)?;
    set_opt(
        &t,
        "estimated_instance_warmup",
        policy.estimated_instance_warmup,
    )?;
    set_opt(&t, "enabled", policy.enabled)?;
    set_opt(
        &t,
        "metric_aggregation_type",
        policy.metric_aggregation_type,
    )?;

    let steps = lua.create_table()?;
    for (idx, s) in policy
        .step_adjustments
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        let st = lua.create_table()?;
        set_opt(
            &st,
            "metric_interval_lower_bound",
            s.metric_interval_lower_bound,
        )?;
        set_opt(
            &st,
            "metric_interval_upper_bound",
            s.metric_interval_upper_bound,
        )?;
        set_opt(&st, "scaling_adjustment", s.scaling_adjustment)?;
        steps.raw_set(idx + 1, st)?;
    }
    t.raw_set("step_adjustments", array(lua, steps))?;

    if let Some(tt) = policy.target_tracking_configuration {
        let c = lua.create_table()?;
        set_opt(&c, "target_value", tt.target_value)?;
        set_opt(&c, "disable_scale_in", tt.disable_scale_in)?;
        if let Some(p) = tt.predefined_metric_specification {
            if let Some(m) = p.predefined_metric_type {
                c.raw_set("predefined_metric_type", m.as_str())?;
            }
            set_opt(&c, "resource_label", p.resource_label)?;
        }
        t.raw_set("target_tracking", c)?;
    }

    let alarms = lua.create_table()?;
    for (idx, alarm) in policy.alarms.unwrap_or_default().into_iter().enumerate() {
        let a = lua.create_table()?;
        set_opt(&a, "name", alarm.alarm_name)?;
        set_opt(&a, "arn", alarm.alarm_arn)?;
        alarms.raw_set(idx + 1, a)?;
    }
    t.raw_set("alarms", array(lua, alarms))?;

    Ok(t)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagAction {
    CreateOrUpdate,
    Delete,
}

impl TagAction {
    fn name(self) -> &'static str {
        match self {
            Self::CreateOrUpdate => "create_or_update_tags",
            Self::Delete => "delete_tags",
        }
    }
}

#[derive(Clone, Debug)]
struct TagEntry {
    key: String,
    value: Option<String>,
}

#[derive(Default, Clone)]
struct TagWriteState {
    tags: Option<Vec<TagEntry>>,
    propagate_at_launch: bool,
}

struct TagWrite {
    client: Client,
    action: TagAction,
    group: String,
    state: Arc<Mutex<TagWriteState>>,
}

stateful!(TagWrite, TagWriteState);

fn propagate_arg(on: Option<Value>) -> LuaResult<bool> {
    bool_arg("create_or_update_tags", ":propagate_at_launch()", on)
}

fn tags_from_value(action: TagAction, value: Value) -> LuaResult<Vec<TagEntry>> {
    let Value::Table(t) = value else {
        return Err(mlua::Error::runtime(format!(
            "{}: expected a table of tags, got {}",
            action.name(),
            value.type_name()
        )));
    };

    let mut out = Vec::new();

    let seq_len = t.raw_len();
    for idx in 1..=seq_len {
        let key: String = t.raw_get(idx)?;
        if action == TagAction::CreateOrUpdate {
            return Err(mlua::Error::runtime(format!(
                "{}: expected a {{[key] = value}} map of tags, not a list of keys",
                action.name()
            )));
        }
        out.push(TagEntry { key, value: None });
    }

    for (key, value) in tag_map_entries(action.name(), &t, seq_len)? {
        out.push(TagEntry {
            key,
            value: Some(value),
        });
    }

    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

impl UserData for TagWrite {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "tags");
        methods.add_function("tags", |_, (ud, value): (AnyUserData, Value)| {
            let action = ud.borrow::<Self>()?.action;
            let tags = tags_from_value(action, value)?;
            Self::update(ud, |s| s.tags = Some(tags))
        });

        methods.add_function(
            "propagate_at_launch",
            |_, (ud, on): (AnyUserData, Option<Value>)| {
                {
                    let this = ud.borrow::<Self>()?;
                    if this.action == TagAction::Delete {
                        return Err(mlua::Error::runtime(
                            "delete_tags: ':propagate_at_launch()' applies to \
                             'create_or_update_tags'; a delete removes the tag either way",
                        ));
                    }
                    this.state.lock().unwrap().propagate_at_launch = propagate_arg(on)?;
                }
                Ok(ud)
            },
        );

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, action, group, state) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.action,
                    this.group.clone(),
                    this.state.lock().unwrap().clone(),
                )
            };

            if group.is_empty() {
                return Err(mlua::Error::runtime(format!(
                    "{}: expected an Auto Scaling group name, got an empty string",
                    action.name()
                )));
            }

            let Some(tags) = state.tags else {
                return Err(mlua::Error::runtime(format!(
                    "{}: set the tags with ':tags()'",
                    action.name()
                )));
            };
            if tags.is_empty() {
                return Err(mlua::Error::runtime(format!(
                    "{}: ':tags()' was given an empty table",
                    action.name()
                )));
            }

            let tags = tags
                .into_iter()
                .map(|entry| {
                    let mut b = aws_sdk_autoscaling::types::Tag::builder()
                        .resource_id(group.clone())
                        .resource_type("auto-scaling-group")
                        .key(entry.key);
                    if let Some(value) = entry.value {
                        b = b.value(value);
                    }
                    if action == TagAction::CreateOrUpdate {
                        b = b.propagate_at_launch(state.propagate_at_launch);
                    }
                    b.build()
                })
                .collect::<Vec<_>>();

            let named = |e: BoxError| sdk_err(action.name(), e);

            match action {
                TagAction::CreateOrUpdate => {
                    client
                        .create_or_update_tags()
                        .set_tags(Some(tags))
                        .send()
                        .await
                        .map_err(|e| named(BoxError::from(e)))?;
                }
                TagAction::Delete => {
                    client
                        .delete_tags()
                        .set_tags(Some(tags))
                        .send()
                        .await
                        .map_err(|e| named(BoxError::from(e)))?;
                }
            }

            respond(&lua, true, Value::Nil)
        });
    }
}

pub(crate) fn module(lua: &Lua, source: ClientSource) -> LuaResult<Table> {
    let exports = lua.create_table()?;

    let c = source.clone();
    exports.raw_set(
        "describe_groups",
        lua.async_function("aws.autoscaling.describe_groups", move |_, ()| {
            let c = c.clone();
            async move {
                Ok(DescribeGroups {
                    client: c.autoscaling().await,
                    state: Arc::new(Mutex::new(DescribeGroupsState::default())),
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "describe_instances",
        lua.async_function(
            "aws.autoscaling.describe_instances",
            move |_, ids: Value| {
                let c = c.clone();
                async move {
                    let ids = match ids {
                        Value::Nil => Vec::new(),
                        other => list_arg("describe_instances", "instance ids", other)?,
                    };
                    Ok(DescribeInstances {
                        client: c.autoscaling().await,
                        ids: Arc::new(Mutex::new(ids)),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "set_desired_capacity",
        lua.async_function(
            "aws.autoscaling.set_desired_capacity",
            move |_, (group, capacity): (String, i32)| {
                let c = c.clone();
                async move {
                    let group = group_arg("set_desired_capacity", group)?;
                    Ok(SetDesiredCapacity {
                        client: c.autoscaling().await,
                        group,
                        capacity,
                        honor_cooldown: Arc::new(Mutex::new(false)),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "update_group",
        lua.async_function("aws.autoscaling.update_group", move |_, group: String| {
            let c = c.clone();
            async move {
                let group = group_arg("update_group", group)?;
                Ok(UpdateGroup {
                    client: c.autoscaling().await,
                    group,
                    state: Arc::new(Mutex::new(UpdateGroupState::default())),
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "start_instance_refresh",
        lua.async_function(
            "aws.autoscaling.start_instance_refresh",
            move |_, group: String| {
                let c = c.clone();
                async move {
                    let group = group_arg("start_instance_refresh", group)?;
                    Ok(StartRefresh {
                        client: c.autoscaling().await,
                        group,
                        state: Arc::new(Mutex::new(StartRefreshState::default())),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "describe_instance_refreshes",
        lua.async_function(
            "aws.autoscaling.describe_instance_refreshes",
            move |_, group: String| {
                let c = c.clone();
                async move {
                    let group = group_arg("describe_instance_refreshes", group)?;
                    Ok(DescribeRefreshes {
                        client: c.autoscaling().await,
                        group,
                        ids: Arc::new(Mutex::new(Vec::new())),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "describe_scaling_activities",
        lua.async_function(
            "aws.autoscaling.describe_scaling_activities",
            move |_, ()| {
                let c = c.clone();
                async move {
                    Ok(DescribeActivities {
                        client: c.autoscaling().await,
                        state: Arc::new(Mutex::new(DescribeActivitiesState::default())),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "describe_policies",
        lua.async_function("aws.autoscaling.describe_policies", move |_, ()| {
            let c = c.clone();
            async move {
                Ok(DescribePolicies {
                    client: c.autoscaling().await,
                    state: Arc::new(Mutex::new(DescribePoliciesState::default())),
                })
            }
        })?,
    )?;

    for (name, action) in [
        ("create_or_update_tags", TagAction::CreateOrUpdate),
        ("delete_tags", TagAction::Delete),
    ] {
        let c = source.clone();
        exports.raw_set(
            name,
            lua.async_function(
                format!("aws.autoscaling.{name}"),
                move |_, group: String| {
                    let c = c.clone();
                    async move {
                        let group = group_arg(action.name(), group)?;
                        Ok(TagWrite {
                            client: c.autoscaling().await,
                            action,
                            group,
                            state: Arc::new(Mutex::new(TagWriteState::default())),
                        })
                    }
                },
            )?,
        )?;
    }

    for (name, action) in [
        ("cancel_instance_refresh", RefreshAction::Cancel),
        ("rollback_instance_refresh", RefreshAction::Rollback),
    ] {
        let c = source.clone();
        exports.raw_set(
            name,
            lua.async_function(
                format!("aws.autoscaling.{name}"),
                move |_, group: String| {
                    let c = c.clone();
                    async move {
                        let group = group_arg(action.name(), group)?;
                        Ok(RefreshControl {
                            client: c.autoscaling().await,
                            action,
                            group,
                            wait: Arc::new(Mutex::new(false)),
                        })
                    }
                },
            )?,
        )?;
    }

    Ok(exports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_autoscaling::types::{LifecycleState, TagDescription};

    #[test]
    fn converts_group_fields_and_members() {
        let lua = Lua::new();
        let group = AutoScalingGroup::builder()
            .auto_scaling_group_name("web-prod")
            .min_size(2)
            .max_size(10)
            .desired_capacity(4)
            .health_check_type("ELB")
            .availability_zones("eu-central-1a")
            .tags(
                TagDescription::builder()
                    .key("Environment")
                    .value("prod")
                    .propagate_at_launch(true)
                    .build(),
            )
            .instances(
                Instance::builder()
                    .instance_id("i-abc")
                    .lifecycle_state(LifecycleState::InService)
                    .health_status("Healthy")
                    .build(),
            )
            .build();

        let t = group_to_table(&lua, group).unwrap();

        assert_eq!(t.get::<String>("name").unwrap(), "web-prod");
        assert_eq!(t.get::<i32>("min_size").unwrap(), 2);
        assert_eq!(t.get::<i32>("max_size").unwrap(), 10);
        assert_eq!(t.get::<i32>("desired_capacity").unwrap(), 4);
        assert_eq!(t.get::<String>("health_check_type").unwrap(), "ELB");
        assert_eq!(
            t.get::<Table>("tags")
                .unwrap()
                .get::<String>("Environment")
                .unwrap(),
            "prod"
        );

        let instances = t.get::<Table>("instances").unwrap();
        let first = instances.get::<Table>(1).unwrap();
        assert_eq!(first.get::<String>("instance_id").unwrap(), "i-abc");
        assert_eq!(first.get::<String>("lifecycle_state").unwrap(), "InService");
        assert_eq!(first.get::<String>("health_status").unwrap(), "Healthy");
    }

    #[test]
    fn absent_collections_become_empty_tables() {
        let lua = Lua::new();
        let group = AutoScalingGroup::builder()
            .auto_scaling_group_name("empty")
            .build();

        let t = group_to_table(&lua, group).unwrap();

        for key in [
            "instances",
            "tags",
            "tag_details",
            "availability_zones",
            "target_group_arns",
        ] {
            let v = t
                .get::<Table>(key)
                .unwrap_or_else(|_| panic!("{key} must be a table"));
            assert_eq!(v.raw_len(), 0, "{key} must be empty");
        }
    }

    #[test]
    fn instance_details_carry_the_group_name() {
        let lua = Lua::new();
        let details = AutoScalingInstanceDetails::builder()
            .instance_id("i-abc")
            .auto_scaling_group_name("web-prod")
            .lifecycle_state("InService")
            .health_status("Healthy")
            .build();

        let t = instance_details_to_table(&lua, details).unwrap();

        assert_eq!(t.get::<String>("instance_id").unwrap(), "i-abc");
        assert_eq!(t.get::<String>("group_name").unwrap(), "web-prod");
        assert_eq!(t.get::<String>("lifecycle_state").unwrap(), "InService");
    }

    #[test]
    fn converts_refresh_fields() {
        let lua = Lua::new();
        let refresh = InstanceRefresh::builder()
            .instance_refresh_id("ir-abc")
            .auto_scaling_group_name("web-prod")
            .status(InstanceRefreshStatus::InProgress)
            .percentage_complete(40)
            .instances_to_update(3)
            .start_time(aws_smithy_types::DateTime::from_secs(1_700_000_000))
            .build();

        let t = refresh_to_table(&lua, refresh).unwrap();

        assert_eq!(t.get::<String>("instance_refresh_id").unwrap(), "ir-abc");
        assert_eq!(t.get::<String>("group_name").unwrap(), "web-prod");
        assert_eq!(t.get::<String>("status").unwrap(), "InProgress");
        assert_eq!(t.get::<i32>("percentage_complete").unwrap(), 40);
        assert_eq!(
            t.get::<String>("start_time").unwrap(),
            "2023-11-14T22:13:20Z"
        );
    }

    #[test]
    fn terminal_statuses_end_the_wait() {
        for status in [
            InstanceRefreshStatus::Successful,
            InstanceRefreshStatus::Failed,
            InstanceRefreshStatus::Cancelled,
            InstanceRefreshStatus::RollbackSuccessful,
            InstanceRefreshStatus::RollbackFailed,
        ] {
            assert!(is_terminal(&status), "{status:?} must be terminal");
        }

        for status in [
            InstanceRefreshStatus::Pending,
            InstanceRefreshStatus::InProgress,
            InstanceRefreshStatus::Baking,
            InstanceRefreshStatus::Cancelling,
            InstanceRefreshStatus::RollbackInProgress,
        ] {
            assert!(!is_terminal(&status), "{status:?} must keep polling");
        }
    }

    #[test]
    fn unknown_status_is_terminal() {
        let status = InstanceRefreshStatus::from("SomethingNewAwsAdded");
        assert!(is_terminal(&status));
    }

    #[test]
    fn tag_details_keep_propagate_at_launch() {
        let lua = Lua::new();
        let group = AutoScalingGroup::builder()
            .auto_scaling_group_name("web-prod")
            .tags(
                TagDescription::builder()
                    .key("Environment")
                    .value("prod")
                    .propagate_at_launch(true)
                    .build(),
            )
            .tags(
                TagDescription::builder()
                    .key("Owner")
                    .value("platform")
                    .propagate_at_launch(false)
                    .build(),
            )
            .build();

        let t = group_to_table(&lua, group).unwrap();

        let tags = t.get::<Table>("tags").unwrap();
        assert_eq!(tags.get::<String>("Environment").unwrap(), "prod");
        assert_eq!(tags.get::<String>("Owner").unwrap(), "platform");

        let details = t.get::<Table>("tag_details").unwrap();
        assert_eq!(details.raw_len(), 2);
        let first = details.get::<Table>(1).unwrap();
        assert_eq!(first.get::<String>("key").unwrap(), "Environment");
        assert_eq!(first.get::<String>("value").unwrap(), "prod");
        assert!(first.get::<bool>("propagate_at_launch").unwrap());
        let second = details.get::<Table>(2).unwrap();
        assert_eq!(second.get::<String>("key").unwrap(), "Owner");
        assert!(!second.get::<bool>("propagate_at_launch").unwrap());
    }

    #[test]
    fn tag_details_omit_an_unset_propagate_flag() {
        let lua = Lua::new();
        let group = AutoScalingGroup::builder()
            .auto_scaling_group_name("web-prod")
            .tags(TagDescription::builder().key("Name").value("web").build())
            .build();

        let t = group_to_table(&lua, group).unwrap();
        let first = t
            .get::<Table>("tag_details")
            .unwrap()
            .get::<Table>(1)
            .unwrap();

        assert_eq!(first.get::<String>("key").unwrap(), "Name");
        assert!(first.get::<Value>("propagate_at_launch").unwrap().is_nil());
    }

    #[test]
    fn delete_tags_reads_both_a_map_and_a_key_list() {
        let lua = Lua::new();

        let map = lua.create_table().unwrap();
        map.raw_set("Env", "prod").unwrap();
        map.raw_set("Name", "web").unwrap();
        let entries = tags_from_value(TagAction::Delete, Value::Table(map)).unwrap();

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].key, "Env");
        assert_eq!(entries[0].value.as_deref(), Some("prod"));
        assert_eq!(entries[1].key, "Name");

        let list = lua.create_table().unwrap();
        list.raw_set(1, "Env").unwrap();
        list.raw_set(2, "Name").unwrap();
        let entries = tags_from_value(TagAction::Delete, Value::Table(list)).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].key, "Env");

        assert!(entries[0].value.is_none());
        assert_eq!(entries[1].key, "Name");
    }

    #[test]
    fn delete_tags_reads_a_mixed_table_as_both() {
        let lua = Lua::new();
        let mixed = lua.create_table().unwrap();
        mixed.raw_set(1, "Legacy").unwrap();
        mixed.raw_set("Env", "prod").unwrap();

        let entries = tags_from_value(TagAction::Delete, Value::Table(mixed)).unwrap();
        assert_eq!(entries.len(), 2);

        assert_eq!(entries[0].key, "Env");
        assert_eq!(entries[0].value.as_deref(), Some("prod"));
        assert_eq!(entries[1].key, "Legacy");
        assert!(entries[1].value.is_none());
    }

    #[test]
    fn create_or_update_tags_refuses_a_key_list() {
        let lua = Lua::new();

        let list = lua.create_table().unwrap();
        list.raw_set(1, "Env").unwrap();
        let err = tags_from_value(TagAction::CreateOrUpdate, Value::Table(list)).unwrap_err();
        assert!(
            err.to_string().contains("create_or_update_tags"),
            "message names the action: {err}"
        );

        let map = lua.create_table().unwrap();
        map.raw_set("Env", "prod").unwrap();
        let entries = tags_from_value(TagAction::CreateOrUpdate, Value::Table(map)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].value.as_deref(), Some("prod"));
    }

    #[test]
    fn tags_rejects_a_non_table() {
        let err = tags_from_value(TagAction::Delete, Value::Integer(42)).unwrap_err();
        assert!(
            err.to_string().contains("expected a table of tags"),
            "unexpected message: {err}"
        );
    }

    #[test]
    fn propagate_at_launch_defaults() {
        assert!(!TagWriteState::default().propagate_at_launch);

        assert!(propagate_arg(None).unwrap());
        assert!(propagate_arg(Some(Value::Boolean(true))).unwrap());
        assert!(!propagate_arg(Some(Value::Boolean(false))).unwrap());

        assert!(propagate_arg(Some(Value::Integer(0))).is_err());
    }

    #[test]
    fn empty_lists_raise() {
        let lua = Lua::new();
        let empty = Value::Table(lua.create_table().unwrap());
        let err = list_arg("describe_groups", "':name()'", empty)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("describe_groups") && err.contains("empty list"),
            "{err}"
        );
        let one = Value::String(lua.create_string("a").unwrap());
        assert_eq!(list_arg("f", "x", one).unwrap(), ["a"]);
    }

    #[test]
    fn group_names_must_not_be_empty() {
        assert!(group_arg("update_group", String::new()).is_err());
        assert_eq!(group_arg("update_group", "g".into()).unwrap(), "g");
    }

    #[test]
    fn launch_template_needs_exactly_one_identifier() {
        let lua = Lua::new();
        let ok: Value = lua
            .load(r#"return {name = "web", version = "$Latest"}"#)
            .eval()
            .unwrap();
        let spec = launch_template_arg("f", ok).unwrap();
        assert_eq!(spec.launch_template_name.as_deref(), Some("web"));
        assert_eq!(spec.version.as_deref(), Some("$Latest"));
        for bad in [
            r#"{version = "1"}"#,
            r#"{id = "lt-1", name = "web"}"#,
            r#""web""#,
        ] {
            let v: Value = lua.load(format!("return {bad}")).eval().unwrap();
            assert!(launch_template_arg("f", v).is_err(), "{bad}");
        }
    }

    #[test]
    fn refresh_knobs_are_range_checked() {
        assert!(ranged(":x", 90, 0, 100).is_ok());
        assert!(ranged(":x", 101, 0, 100).is_err());
        assert!(ranged(":x", 99, 100, 200).is_err());
    }

    #[test]
    fn tag_values_are_coerced_like_ec2() {
        let lua = Lua::new();
        let t: Value = lua.load(r#"return {Count = 3, On = true}"#).eval().unwrap();
        let tags = tags_from_value(TagAction::CreateOrUpdate, t).unwrap();
        assert_eq!(tags[0].value.as_deref(), Some("3"));
        assert_eq!(tags[1].value.as_deref(), Some("true"));
    }

    #[test]
    fn empty_group_lists_are_array_marked() {
        let lua = Lua::new();
        let group = AutoScalingGroup::builder()
            .auto_scaling_group_name("g")
            .min_size(0)
            .max_size(0)
            .desired_capacity(0)
            .default_cooldown(0)
            .health_check_type("EC2")
            .created_time(aws_smithy_types::DateTime::from_secs(0))
            .set_availability_zones(Some(vec![]))
            .build();
        let t = group_to_table(&lua, group).unwrap();
        let marked = mlua::LuaSerdeExt::array_metatable(&lua);
        for field in [
            "load_balancer_names",
            "termination_policies",
            "suspended_processes",
            "availability_zones",
            "target_group_arns",
            "tag_details",
            "instances",
        ] {
            let l: Table = t.raw_get(field).unwrap();
            assert!(l.metatable() == Some(marked.clone()), "{field}");
        }
    }
}
