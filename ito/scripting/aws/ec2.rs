use crate::scripting::args::{LuaExt, Methods};
use std::result::Result as StdResult;

use aws_sdk_ec2::Client;
use aws_sdk_ec2::types::{Filter, Image, Instance, InstanceStateChange, Snapshot};
use aws_smithy_types::error::metadata::ProvideErrorMetadata;
use mlua::{
    AnyUserData, Lua, MultiValue, Result as LuaResult, Table, UserData, UserDataMethods, Value,
};
use std::sync::{Arc, Mutex};

use super::{
    BoxError, ClientSource, StatefulBuilder, array, date_to_string, is_not_found, non_empty,
    respond, sdk_err, set_opt, stateful, string_list, tag_map_entries,
};

fn tags_to_table(lua: &Lua, tags: Option<Vec<aws_sdk_ec2::types::Tag>>) -> LuaResult<Table> {
    let t = lua.create_table()?;
    for tag in tags.unwrap_or_default() {
        if let (Some(key), Some(value)) = (tag.key, tag.value) {
            t.raw_set(key, value)?;
        }
    }
    Ok(t)
}

fn is_dry_run_success(err: &impl ProvideErrorMetadata) -> bool {
    err.code() == Some("DryRunOperation")
}

fn dry_run_ok(lua: &Lua) -> LuaResult<MultiValue> {
    let env = lua.create_table()?;
    env.raw_set("ok", true)?;
    env.raw_set("dry_run", true)?;
    Ok(MultiValue::from_vec(vec![
        Value::Table(env),
        Value::Table(array(lua, lua.create_table()?)),
    ]))
}

#[derive(Default, Clone)]
struct DescribeInstancesState {
    instance_ids: Vec<String>,
    filters: Vec<(String, Vec<String>)>,
}

struct DescribeInstances {
    client: Client,
    state: Arc<Mutex<DescribeInstancesState>>,
}

stateful!(DescribeInstances, DescribeInstancesState);

impl DescribeInstances {
    fn new(client: Client) -> Self {
        Self {
            client,
            state: Arc::new(Mutex::new(DescribeInstancesState::default())),
        }
    }

    async fn collect(
        client: Client,
        state: DescribeInstancesState,
    ) -> StdResult<Vec<Instance>, BoxError> {
        let mut req = client.describe_instances();

        if !state.instance_ids.is_empty() {
            req = req.set_instance_ids(Some(state.instance_ids));
        }

        if !state.filters.is_empty() {
            req = req.set_filters(Some(build_filters(state.filters)));
        }

        let mut stream = req.into_paginator().items().send();
        let mut instances = Vec::new();
        while let Some(reservation) = stream.next().await {
            let reservation = match reservation {
                Ok(r) => r,

                Err(e) if is_not_found(&e) => return Ok(Vec::new()),
                Err(e) => return Err(e.into()),
            };
            instances.extend(reservation.instances.unwrap_or_default());
        }
        Ok(instances)
    }
}

impl UserData for DescribeInstances {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "describe_instances");

        methods.add_function("ids", |_, (ud, ids): (AnyUserData, Value)| {
            let ids = string_list("ec2:ids", ids)?;
            Self::update(ud, |s| s.instance_ids.extend(ids))
        });

        methods.add_function("id", |_, (ud, id): (AnyUserData, String)| {
            let id = non_empty("ec2:id", id)?;
            Self::update(ud, |s| s.instance_ids.push(id))
        });

        methods.add_function(
            "tag",
            |_, (ud, key, values): (AnyUserData, String, Value)| {
                let values = string_list("ec2:tag", values)?;
                push_filter::<Self>(&ud, format!("tag:{key}"), values)?;
                Ok(ud)
            },
        );

        add_filters::<Self, _>(
            methods,
            &[
                ("tag_key", "tag-key"),
                ("name", "tag:Name"),
                ("instance_state", "instance-state-name"),
                ("instance_type", "instance-type"),
                ("vpc_id", "vpc-id"),
                ("subnet_id", "subnet-id"),
            ],
        );

        methods.add_function(
            "filter",
            |_, (ud, name, values): (AnyUserData, String, Value)| {
                let values = string_list("ec2:filter", values)?;
                push_filter::<Self>(&ud, name, values)?;
                Ok(ud)
            },
        );

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, state) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.state.lock().unwrap().clone())
            };

            let instances = DescribeInstances::collect(client, state)
                .await
                .map_err(|e| sdk_err("describe_instances", e))?;

            let out = lua.create_table()?;
            for (idx, instance) in instances.into_iter().enumerate() {
                out.raw_set(idx + 1, instance_to_table(&lua, instance)?)?;
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

trait Filtered {
    fn filters_mut(&mut self) -> &mut Vec<(String, Vec<String>)>;
}

macro_rules! filtered {
    ($($state:ty),*) => {$(
        impl Filtered for $state {
            fn filters_mut(&mut self) -> &mut Vec<(String, Vec<String>)> {
                &mut self.filters
            }
        }
    )*};
}
filtered!(
    DescribeInstancesState,
    DescribeImagesState,
    DescribeSnapshotsState,
    DescribeInstanceStatusState
);

fn push_filter<B: StatefulBuilder>(
    ud: &AnyUserData,
    name: String,
    values: Vec<String>,
) -> LuaResult<()>
where
    B::State: Filtered,
{
    ud.borrow::<B>()?
        .state()
        .lock()
        .unwrap()
        .filters_mut()
        .push((name, values));
    Ok(())
}

fn add_filters<B, M>(methods: &mut Methods<'_, M>, table: &[(&'static str, &'static str)])
where
    B: StatefulBuilder,
    B::State: Filtered,
    M: UserDataMethods<B>,
{
    for &(method, filter) in table {
        methods.add_function(method, move |_, (ud, values): (AnyUserData, Value)| {
            let values = string_list(&format!("ec2:{method}"), values)?;
            push_filter::<B>(&ud, filter.to_string(), values)?;
            Ok(ud)
        });
    }
}

fn instance_to_table(lua: &Lua, instance: Instance) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "instance_id", instance.instance_id)?;
    set_opt(&t, "image_id", instance.image_id)?;
    set_opt(
        &t,
        "instance_type",
        instance.instance_type.map(|v| v.as_str().to_string()),
    )?;
    set_opt(
        &t,
        "architecture",
        instance.architecture.map(|v| v.as_str().to_string()),
    )?;
    set_opt(&t, "private_ip_address", instance.private_ip_address)?;
    set_opt(&t, "public_ip_address", instance.public_ip_address)?;
    set_opt(&t, "vpc_id", instance.vpc_id)?;
    set_opt(&t, "subnet_id", instance.subnet_id)?;
    set_opt(
        &t,
        "state_transition_reason",
        instance.state_transition_reason,
    )?;

    if let Some(state) = instance.state {
        set_opt(
            &t,
            "state",
            state.name.map(|name| name.as_str().to_string()),
        )?;
        set_opt(&t, "state_code", state.code)?;
    }

    if let Some(placement) = instance.placement
        && let Some(az) = placement.availability_zone
    {
        t.raw_set("availability_zone", az)?;
    }

    set_opt(
        &t,
        "launch_time",
        instance.launch_time.as_ref().and_then(date_to_string),
    )?;

    t.raw_set("tags", tags_to_table(lua, instance.tags)?)?;

    Ok(t)
}

#[derive(Default, Clone)]
struct DescribeImagesState {
    image_ids: Vec<String>,
    owners: Vec<String>,
    filters: Vec<(String, Vec<String>)>,
    include_deprecated: bool,
}

struct DescribeImages {
    client: Client,
    state: Arc<Mutex<DescribeImagesState>>,
}

stateful!(DescribeImages, DescribeImagesState);

impl UserData for DescribeImages {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "describe_images");
        methods.add_function("id", |_, (ud, id): (AnyUserData, String)| {
            let id = non_empty("ec2:id", id)?;
            Self::update(ud, |s| s.image_ids.push(id))
        });

        methods.add_function("ids", |_, (ud, ids): (AnyUserData, Value)| {
            let ids = string_list("ec2:ids", ids)?;
            Self::update(ud, |s| s.image_ids.extend(ids))
        });

        methods.add_function("owner", |_, (ud, owners): (AnyUserData, Value)| {
            let owners = string_list("ec2:owner", owners)?;
            Self::update(ud, |s| s.owners.extend(owners))
        });

        add_filters::<Self, _>(
            methods,
            &[
                ("name", "name"),
                ("tag_key", "tag-key"),
                ("state", "state"),
                ("architecture", "architecture"),
            ],
        );

        methods.add_function(
            "tag",
            |_, (ud, key, values): (AnyUserData, String, Value)| {
                let values = string_list("ec2:tag", values)?;
                push_filter::<Self>(&ud, format!("tag:{key}"), values)?;
                Ok(ud)
            },
        );

        methods.add_function("include_deprecated", |_, ud: AnyUserData| {
            Self::update(ud, |s| s.include_deprecated = true)
        });

        methods.add_function(
            "filter",
            |_, (ud, name, values): (AnyUserData, String, Value)| {
                let values = string_list("ec2:filter", values)?;
                push_filter::<Self>(&ud, name, values)?;
                Ok(ud)
            },
        );

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, state) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.state.lock().unwrap().clone())
            };

            let mut req = client.describe_images();
            if !state.image_ids.is_empty() {
                req = req.set_image_ids(Some(state.image_ids));
            }
            if !state.owners.is_empty() {
                req = req.set_owners(Some(state.owners));
            }
            if state.include_deprecated {
                req = req.include_deprecated(true);
            }
            if !state.filters.is_empty() {
                req = req.set_filters(Some(build_filters(state.filters)));
            }

            let out = lua.create_table()?;
            let mut idx = 0;
            let mut stream = req.into_paginator().items().send();
            while let Some(image) = stream.next().await {
                let image = match image {
                    Ok(v) => v,

                    Err(e) if is_not_found(&e) => {
                        return respond(&lua, true, Value::Table(array(&lua, lua.create_table()?)));
                    }
                    Err(e) => return Err(sdk_err("describe_images", e)),
                };
                idx += 1;
                out.raw_set(idx, image_to_table(&lua, image)?)?;
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

fn image_to_table(lua: &Lua, image: Image) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "image_id", image.image_id)?;
    set_opt(&t, "name", image.name)?;
    set_opt(&t, "description", image.description)?;
    set_opt(&t, "owner_id", image.owner_id)?;
    set_opt(&t, "owner_alias", image.image_owner_alias)?;
    set_opt(&t, "state", image.state.map(|v| v.as_str().to_string()))?;
    set_opt(
        &t,
        "architecture",
        image.architecture.map(|v| v.as_str().to_string()),
    )?;
    set_opt(
        &t,
        "root_device_type",
        image.root_device_type.map(|v| v.as_str().to_string()),
    )?;
    set_opt(
        &t,
        "virtualization_type",
        image.virtualization_type.map(|v| v.as_str().to_string()),
    )?;
    set_opt(&t, "public", image.public)?;

    set_opt(&t, "creation_date", image.creation_date)?;
    set_opt(&t, "deprecation_time", image.deprecation_time)?;

    t.raw_set("tags", tags_to_table(lua, image.tags)?)?;

    Ok(t)
}

#[derive(Default, Clone)]
struct DescribeSnapshotsState {
    snapshot_ids: Vec<String>,
    owners: Vec<String>,
    filters: Vec<(String, Vec<String>)>,
}

struct DescribeSnapshots {
    client: Client,
    state: Arc<Mutex<DescribeSnapshotsState>>,
}

stateful!(DescribeSnapshots, DescribeSnapshotsState);

impl UserData for DescribeSnapshots {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "describe_snapshots");
        methods.add_function("id", |_, (ud, id): (AnyUserData, String)| {
            let id = non_empty("ec2:id", id)?;
            Self::update(ud, |s| s.snapshot_ids.push(id))
        });

        methods.add_function("ids", |_, (ud, ids): (AnyUserData, Value)| {
            let ids = string_list("ec2:ids", ids)?;
            Self::update(ud, |s| s.snapshot_ids.extend(ids))
        });

        methods.add_function("owner", |_, (ud, owners): (AnyUserData, Value)| {
            let owners = string_list("ec2:owner", owners)?;
            Self::update(ud, |s| s.owners.extend(owners))
        });

        add_filters::<Self, _>(
            methods,
            &[
                ("volume_id", "volume-id"),
                ("status", "status"),
                ("tag_key", "tag-key"),
            ],
        );

        methods.add_function(
            "tag",
            |_, (ud, key, values): (AnyUserData, String, Value)| {
                let values = string_list("ec2:tag", values)?;
                push_filter::<Self>(&ud, format!("tag:{key}"), values)?;
                Ok(ud)
            },
        );

        methods.add_function(
            "filter",
            |_, (ud, name, values): (AnyUserData, String, Value)| {
                let values = string_list("ec2:filter", values)?;
                push_filter::<Self>(&ud, name, values)?;
                Ok(ud)
            },
        );

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, state) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.state.lock().unwrap().clone())
            };

            let mut req = client.describe_snapshots();
            if !state.snapshot_ids.is_empty() {
                req = req.set_snapshot_ids(Some(state.snapshot_ids));
            }
            if !state.owners.is_empty() {
                req = req.set_owner_ids(Some(state.owners));
            }
            if !state.filters.is_empty() {
                req = req.set_filters(Some(build_filters(state.filters)));
            }

            let out = lua.create_table()?;
            let mut idx = 0;
            let mut stream = req.into_paginator().items().send();
            while let Some(snapshot) = stream.next().await {
                let snapshot = match snapshot {
                    Ok(v) => v,

                    Err(e) if is_not_found(&e) => {
                        return respond(&lua, true, Value::Table(array(&lua, lua.create_table()?)));
                    }
                    Err(e) => return Err(sdk_err("describe_snapshots", e)),
                };
                idx += 1;
                out.raw_set(idx, snapshot_to_table(&lua, snapshot)?)?;
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

fn snapshot_to_table(lua: &Lua, snapshot: Snapshot) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "snapshot_id", snapshot.snapshot_id)?;
    set_opt(&t, "volume_id", snapshot.volume_id)?;
    set_opt(&t, "description", snapshot.description)?;
    set_opt(&t, "owner_id", snapshot.owner_id)?;
    set_opt(&t, "state", snapshot.state.map(|v| v.as_str().to_string()))?;
    set_opt(&t, "state_message", snapshot.state_message)?;
    set_opt(&t, "progress", snapshot.progress)?;
    set_opt(&t, "volume_size", snapshot.volume_size)?;
    set_opt(&t, "encrypted", snapshot.encrypted)?;
    set_opt(
        &t,
        "storage_tier",
        snapshot.storage_tier.map(|v| v.as_str().to_string()),
    )?;
    set_opt(
        &t,
        "start_time",
        snapshot.start_time.as_ref().and_then(date_to_string),
    )?;

    t.raw_set("tags", tags_to_table(lua, snapshot.tags)?)?;

    Ok(t)
}

#[derive(Default, Clone)]
struct DescribeInstanceStatusState {
    instance_ids: Vec<String>,
    filters: Vec<(String, Vec<String>)>,
    include_all_instances: bool,
}

struct DescribeInstanceStatus {
    client: Client,
    state: Arc<Mutex<DescribeInstanceStatusState>>,
}

stateful!(DescribeInstanceStatus, DescribeInstanceStatusState);

impl UserData for DescribeInstanceStatus {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "describe_instance_status");
        methods.add_function("id", |_, (ud, id): (AnyUserData, String)| {
            let id = non_empty("ec2:id", id)?;
            Self::update(ud, |s| s.instance_ids.push(id))
        });

        methods.add_function("ids", |_, (ud, ids): (AnyUserData, Value)| {
            let ids = string_list("ec2:ids", ids)?;
            Self::update(ud, |s| s.instance_ids.extend(ids))
        });

        methods.add_function("include_all_instances", |_, ud: AnyUserData| {
            Self::update(ud, |s| s.include_all_instances = true)
        });

        methods.add_function(
            "tag",
            |_, (ud, key, values): (AnyUserData, String, Value)| {
                let values = string_list("ec2:tag", values)?;
                push_filter::<Self>(&ud, format!("tag:{key}"), values)?;
                Ok(ud)
            },
        );

        add_filters::<Self, _>(methods, &[("tag_key", "tag-key"), ("name", "tag:Name")]);

        methods.add_function(
            "filter",
            |_, (ud, name, values): (AnyUserData, String, Value)| {
                let values = string_list("ec2:filter", values)?;
                push_filter::<Self>(&ud, name, values)?;
                Ok(ud)
            },
        );

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, state) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.state.lock().unwrap().clone())
            };

            let mut req = client.describe_instance_status();
            if !state.instance_ids.is_empty() {
                req = req.set_instance_ids(Some(state.instance_ids));
            }
            if state.include_all_instances {
                req = req.include_all_instances(true);
            }
            if !state.filters.is_empty() {
                req = req.set_filters(Some(build_filters(state.filters)));
            }

            let out = lua.create_table()?;
            let mut idx = 0;
            let mut stream = req.into_paginator().items().send();
            while let Some(status) = stream.next().await {
                let status = match status {
                    Ok(v) => v,

                    Err(e) if is_not_found(&e) => {
                        return respond(&lua, true, Value::Table(array(&lua, lua.create_table()?)));
                    }
                    Err(e) => return Err(sdk_err("describe_instance_status", e)),
                };
                idx += 1;
                out.raw_set(idx, instance_status_to_table(&lua, status)?)?;
            }

            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

fn status_summary_to_table(
    lua: &Lua,
    summary: aws_sdk_ec2::types::InstanceStatusSummary,
) -> LuaResult<Table> {
    let t = lua.create_table()?;
    set_opt(&t, "status", summary.status.map(|v| v.as_str().to_string()))?;
    let details = lua.create_table()?;
    for (idx, d) in summary.details.unwrap_or_default().into_iter().enumerate() {
        let dt = lua.create_table()?;
        set_opt(&dt, "name", d.name.map(|v| v.as_str().to_string()))?;
        set_opt(&dt, "status", d.status.map(|v| v.as_str().to_string()))?;
        set_opt(
            &dt,
            "impaired_since",
            d.impaired_since.as_ref().and_then(date_to_string),
        )?;
        details.raw_set(idx + 1, dt)?;
    }
    t.raw_set("details", array(lua, details))?;
    Ok(t)
}

fn instance_status_to_table(
    lua: &Lua,
    status: aws_sdk_ec2::types::InstanceStatus,
) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "instance_id", status.instance_id)?;
    set_opt(&t, "availability_zone", status.availability_zone)?;
    if let Some(state) = status.instance_state {
        set_opt(
            &t,
            "instance_state",
            state.name.map(|name| name.as_str().to_string()),
        )?;
        set_opt(&t, "instance_state_code", state.code)?;
    }
    if let Some(v) = status.instance_status {
        t.raw_set("instance_status", status_summary_to_table(lua, v)?)?;
    }
    if let Some(v) = status.system_status {
        t.raw_set("system_status", status_summary_to_table(lua, v)?)?;
    }

    let events = lua.create_table()?;
    for (idx, event) in status.events.unwrap_or_default().into_iter().enumerate() {
        let e = lua.create_table()?;
        set_opt(&e, "id", event.instance_event_id)?;
        set_opt(&e, "code", event.code.map(|v| v.as_str().to_string()))?;
        set_opt(&e, "description", event.description)?;
        set_opt(
            &e,
            "not_before",
            event.not_before.as_ref().and_then(date_to_string),
        )?;
        set_opt(
            &e,
            "not_after",
            event.not_after.as_ref().and_then(date_to_string),
        )?;
        set_opt(
            &e,
            "not_before_deadline",
            event.not_before_deadline.as_ref().and_then(date_to_string),
        )?;
        events.raw_set(idx + 1, e)?;
    }
    t.raw_set("events", array(lua, events))?;

    Ok(t)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lifecycle {
    Start,
    Stop,
    Reboot,
    Terminate,
}

impl Lifecycle {
    fn name(self) -> &'static str {
        match self {
            Self::Start => "start_instances",
            Self::Stop => "stop_instances",
            Self::Reboot => "reboot_instances",
            Self::Terminate => "terminate_instances",
        }
    }
}

#[derive(Clone)]
struct LifecycleState {
    instance_ids: Vec<String>,
    dry_run: bool,
    force: bool,
    hibernate: bool,
}

struct LifecycleAction {
    client: Client,
    action: Lifecycle,
    state: Arc<Mutex<LifecycleState>>,
}

stateful!(LifecycleAction, LifecycleState);

impl UserData for LifecycleAction {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "action");

        methods.add_function("dry_run", |_, ud: AnyUserData| {
            Self::update(ud, |s| s.dry_run = true)
        });

        methods.add_function("force", |_, ud: AnyUserData| {
            {
                let this = ud.borrow::<Self>()?;
                stop_only(this.action, "force")?;
                this.state.lock().unwrap().force = true;
            }
            Ok(ud)
        });

        methods.add_function("hibernate", |_, ud: AnyUserData| {
            {
                let this = ud.borrow::<Self>()?;
                stop_only(this.action, "hibernate")?;
                this.state.lock().unwrap().hibernate = true;
            }
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, action, state) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.action,
                    this.state.lock().unwrap().clone(),
                )
            };

            if state.instance_ids.is_empty() {
                return Err(mlua::Error::runtime(format!(
                    "{}: expected at least one instance id",
                    action.name()
                )));
            }

            let ids = state.instance_ids;
            let changes = match action {
                Lifecycle::Start => {
                    let out = client
                        .start_instances()
                        .set_instance_ids(Some(ids))
                        .dry_run(state.dry_run)
                        .send()
                        .await;
                    match out {
                        Ok(out) => out.starting_instances.unwrap_or_default(),
                        Err(e) if is_dry_run_success(&e) => return dry_run_ok(&lua),
                        Err(e) => return Err(sdk_err("start_instances", e)),
                    }
                }
                Lifecycle::Stop => {
                    let out = client
                        .stop_instances()
                        .set_instance_ids(Some(ids))
                        .dry_run(state.dry_run)
                        .force(state.force)
                        .hibernate(state.hibernate)
                        .send()
                        .await;
                    match out {
                        Ok(out) => out.stopping_instances.unwrap_or_default(),
                        Err(e) if is_dry_run_success(&e) => return dry_run_ok(&lua),
                        Err(e) => return Err(sdk_err("stop_instances", e)),
                    }
                }
                Lifecycle::Terminate => {
                    let out = client
                        .terminate_instances()
                        .set_instance_ids(Some(ids))
                        .dry_run(state.dry_run)
                        .send()
                        .await;
                    match out {
                        Ok(out) => out.terminating_instances.unwrap_or_default(),
                        Err(e) if is_dry_run_success(&e) => return dry_run_ok(&lua),
                        Err(e) => return Err(sdk_err("terminate_instances", e)),
                    }
                }

                Lifecycle::Reboot => {
                    let out = client
                        .reboot_instances()
                        .set_instance_ids(Some(ids))
                        .dry_run(state.dry_run)
                        .send()
                        .await;
                    match out {
                        Ok(_) => Vec::new(),
                        Err(e) if is_dry_run_success(&e) => return dry_run_ok(&lua),
                        Err(e) => return Err(sdk_err("reboot_instances", e)),
                    }
                }
            };

            let out = lua.create_table()?;
            for (idx, change) in changes.into_iter().enumerate() {
                out.raw_set(idx + 1, state_change_to_table(&lua, change)?)?;
            }
            respond(&lua, true, Value::Table(array(&lua, out)))
        });
    }
}

fn stop_only(action: Lifecycle, method: &str) -> LuaResult<()> {
    if action == Lifecycle::Stop {
        return Ok(());
    }
    Err(mlua::Error::runtime(format!(
        "{}: ':{method}()' applies to stop_instances only",
        action.name()
    )))
}

fn state_change_to_table(lua: &Lua, change: InstanceStateChange) -> LuaResult<Table> {
    let t = lua.create_table()?;

    set_opt(&t, "instance_id", change.instance_id)?;
    if let Some(state) = change.current_state {
        set_opt(
            &t,
            "current_state",
            state.name.map(|name| name.as_str().to_string()),
        )?;
        set_opt(&t, "current_state_code", state.code)?;
    }
    if let Some(state) = change.previous_state {
        set_opt(
            &t,
            "previous_state",
            state.name.map(|name| name.as_str().to_string()),
        )?;
        set_opt(&t, "previous_state_code", state.code)?;
    }

    Ok(t)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagAction {
    Create,
    Delete,
}

impl TagAction {
    fn name(self) -> &'static str {
        match self {
            Self::Create => "create_tags",
            Self::Delete => "delete_tags",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct TagSpec {
    key: String,
    value: Option<String>,
}

#[derive(Clone)]
struct TagState {
    resources: Vec<String>,

    tags: Option<Vec<TagSpec>>,
    dry_run: bool,
}

struct TagRequest {
    client: Client,
    action: TagAction,
    state: Arc<Mutex<TagState>>,
}

stateful!(TagRequest, TagState);

fn value_to_tag_specs(value: Value, allow_key_only: bool, action: &str) -> LuaResult<Vec<TagSpec>> {
    let Value::Table(t) = value else {
        return Err(mlua::Error::runtime(format!(
            "{action}: expected a table of tags, got {}",
            value.type_name()
        )));
    };

    let mut out = Vec::new();

    let seq_len = t.raw_len();
    for idx in 1..=seq_len {
        let key = match t.raw_get::<Value>(idx)? {
            Value::String(s) if !s.as_bytes().is_empty() => s.to_str()?.to_string(),
            other => {
                return Err(mlua::Error::runtime(format!(
                    "{action}: tag keys must be non-empty strings, got {}",
                    other.type_name()
                )));
            }
        };
        if !allow_key_only {
            return Err(mlua::Error::runtime(format!(
                "{action}: tags must be a {{[key] = value}} map, got a key without a value ({key:?})"
            )));
        }
        out.push(TagSpec { key, value: None });
    }

    for (key, value) in tag_map_entries(action, &t, seq_len)? {
        out.push(TagSpec {
            key,
            value: Some(value),
        });
    }

    Ok(out)
}

fn build_tags(tags: Vec<TagSpec>) -> Vec<aws_sdk_ec2::types::Tag> {
    tags.into_iter()
        .map(|spec| {
            let b = aws_sdk_ec2::types::Tag::builder().key(spec.key);

            match spec.value {
                Some(v) => b.value(v).build(),
                None => b.build(),
            }
        })
        .collect()
}

impl UserData for TagRequest {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "tags");

        methods.add_function("tags", |_, (ud, tags): (AnyUserData, Value)| {
            {
                let this = ud.borrow::<Self>()?;
                let specs =
                    value_to_tag_specs(tags, this.action == TagAction::Delete, this.action.name())?;
                this.state.lock().unwrap().tags = Some(specs);
            }
            Ok(ud)
        });

        methods.add_function("dry_run", |_, ud: AnyUserData| {
            Self::update(ud, |s| s.dry_run = true)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, action, state) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.action,
                    this.state.lock().unwrap().clone(),
                )
            };

            let tags = check_tag_request(action, &state)?;
            let resources = state.resources;
            let tags = build_tags(tags);

            match action {
                TagAction::Create => {
                    let out = client
                        .create_tags()
                        .set_resources(Some(resources))
                        .set_tags(Some(tags))
                        .dry_run(state.dry_run)
                        .send()
                        .await;
                    match out {
                        Ok(_) => {}
                        Err(e) if is_dry_run_success(&e) => return dry_run_ok(&lua),
                        Err(e) => return Err(sdk_err("create_tags", e)),
                    }
                }
                TagAction::Delete => {
                    let out = client
                        .delete_tags()
                        .set_resources(Some(resources))
                        .set_tags(Some(tags))
                        .dry_run(state.dry_run)
                        .send()
                        .await;
                    match out {
                        Ok(_) => {}
                        Err(e) if is_dry_run_success(&e) => return dry_run_ok(&lua),
                        Err(e) => return Err(sdk_err("delete_tags", e)),
                    }
                }
            }

            respond(&lua, true, Value::Nil)
        });
    }
}

fn check_tag_request(action: TagAction, state: &TagState) -> LuaResult<Vec<TagSpec>> {
    if state.resources.is_empty() {
        return Err(mlua::Error::runtime(format!(
            "{}: expected at least one resource id",
            action.name()
        )));
    }

    let Some(tags) = state.tags.as_ref() else {
        return Err(mlua::Error::runtime(match action {
            TagAction::Delete => format!(
                "{}: expected ':tags()' — pass the keys to delete; there is no \
                 shorthand for deleting every tag",
                action.name()
            ),
            TagAction::Create => format!("{}: expected at least one tag", action.name()),
        }));
    };

    if tags.is_empty() {
        return Err(mlua::Error::runtime(format!(
            "{}: expected at least one tag",
            action.name()
        )));
    }

    Ok(tags.clone())
}

fn build_filters(filters: Vec<(String, Vec<String>)>) -> Vec<Filter> {
    filters
        .into_iter()
        .map(|(name, values)| {
            Filter::builder()
                .name(name)
                .set_values(Some(values))
                .build()
        })
        .collect()
}

pub(crate) fn module(lua: &Lua, source: ClientSource) -> LuaResult<Table> {
    let exports = lua.create_table()?;

    let c = source.clone();
    exports.raw_set(
        "describe_instances",
        lua.async_function("aws.ec2.describe_instances", move |_, ()| {
            let c = c.clone();
            async move { Ok(DescribeInstances::new(c.ec2().await)) }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "describe_images",
        lua.async_function("aws.ec2.describe_images", move |_, ()| {
            let c = c.clone();
            async move {
                Ok(DescribeImages {
                    client: c.ec2().await,
                    state: Arc::new(Mutex::new(DescribeImagesState::default())),
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "describe_snapshots",
        lua.async_function("aws.ec2.describe_snapshots", move |_, ()| {
            let c = c.clone();
            async move {
                Ok(DescribeSnapshots {
                    client: c.ec2().await,
                    state: Arc::new(Mutex::new(DescribeSnapshotsState::default())),
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "describe_instance_status",
        lua.async_function("aws.ec2.describe_instance_status", move |_, ()| {
            let c = c.clone();
            async move {
                Ok(DescribeInstanceStatus {
                    client: c.ec2().await,
                    state: Arc::new(Mutex::new(DescribeInstanceStatusState::default())),
                })
            }
        })?,
    )?;

    for (name, action) in [
        ("start_instances", Lifecycle::Start),
        ("stop_instances", Lifecycle::Stop),
        ("reboot_instances", Lifecycle::Reboot),
        ("terminate_instances", Lifecycle::Terminate),
    ] {
        let c = source.clone();
        exports.raw_set(
            name,
            lua.async_function(format!("aws.ec2.{name}"), move |_, ids: Value| {
                let c = c.clone();
                async move {
                    let instance_ids = string_list(name, ids)?;
                    Ok(LifecycleAction {
                        client: c.ec2().await,
                        action,
                        state: Arc::new(Mutex::new(LifecycleState {
                            instance_ids,
                            dry_run: false,
                            force: false,
                            hibernate: false,
                        })),
                    })
                }
            })?,
        )?;
    }

    for (name, action) in [
        ("create_tags", TagAction::Create),
        ("delete_tags", TagAction::Delete),
    ] {
        let c = source.clone();
        exports.raw_set(
            name,
            lua.async_function(format!("aws.ec2.{name}"), move |_, resources: Value| {
                let c = c.clone();
                async move {
                    let resources = string_list(name, resources)?;
                    Ok(TagRequest {
                        client: c.ec2().await,
                        action,
                        state: Arc::new(Mutex::new(TagState {
                            resources,
                            tags: None,
                            dry_run: false,
                        })),
                    })
                }
            })?,
        )?;
    }

    Ok(exports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_ec2::types::{
        ArchitectureValues, ImageState, InstanceState, InstanceStateName, InstanceType,
        SnapshotState, Tag,
    };

    #[test]
    fn converts_instance_fields_and_flattens_state() {
        let lua = Lua::new();
        let instance = Instance::builder()
            .instance_id("i-abc123")
            .instance_type(InstanceType::T3Micro)
            .state(
                InstanceState::builder()
                    .name(InstanceStateName::Running)
                    .code(16)
                    .build(),
            )
            .tags(Tag::builder().key("Name").value("web-1").build())
            .build();

        let t = instance_to_table(&lua, instance).unwrap();

        assert_eq!(t.get::<String>("instance_id").unwrap(), "i-abc123");
        assert_eq!(t.get::<String>("instance_type").unwrap(), "t3.micro");
        assert_eq!(t.get::<String>("state").unwrap(), "running");
        assert_eq!(t.get::<i32>("state_code").unwrap(), 16);
        assert_eq!(
            t.get::<Table>("tags")
                .unwrap()
                .get::<String>("Name")
                .unwrap(),
            "web-1"
        );
    }

    #[test]
    fn absent_tags_become_empty_table_not_nil() {
        let lua = Lua::new();
        let instance = Instance::builder().instance_id("i-notags").build();

        let t = instance_to_table(&lua, instance).unwrap();

        let tags = t.get::<Table>("tags").expect("tags must be a table");
        assert_eq!(tags.raw_len(), 0);
        assert!(t.get::<Value>("vpc_id").unwrap().is_nil());
    }

    #[test]
    fn accepts_single_string_or_list() {
        let lua = Lua::new();
        let single = Value::String(lua.create_string("web").unwrap());
        assert_eq!(string_list("t", single).unwrap(), vec!["web"]);

        let list = lua.create_table().unwrap();
        list.raw_set(1, "web").unwrap();
        list.raw_set(2, "api").unwrap();
        assert_eq!(
            string_list("t", Value::Table(list)).unwrap(),
            vec!["web", "api"]
        );
    }

    #[test]
    fn rejects_non_string_values() {
        let err = string_list("t", Value::Integer(42)).unwrap_err();
        assert!(
            err.to_string()
                .contains("expected string or array of strings")
        );
    }

    #[test]
    fn converts_image_fields() {
        let lua = Lua::new();
        let image = Image::builder()
            .image_id("ami-abc")
            .name("base-2024")
            .state(ImageState::Available)
            .architecture(ArchitectureValues::X8664)
            .creation_date("2024-01-02T03:04:05.000Z")
            .public(false)
            .tags(Tag::builder().key("Role").value("base").build())
            .build();

        let t = image_to_table(&lua, image).unwrap();

        assert_eq!(t.get::<String>("image_id").unwrap(), "ami-abc");
        assert_eq!(t.get::<String>("name").unwrap(), "base-2024");
        assert_eq!(t.get::<String>("state").unwrap(), "available");
        assert_eq!(t.get::<String>("architecture").unwrap(), "x86_64");
        assert!(!t.get::<bool>("public").unwrap());
        assert_eq!(
            t.get::<Table>("tags")
                .unwrap()
                .get::<String>("Role")
                .unwrap(),
            "base"
        );
    }

    #[test]
    fn converts_snapshot_fields() {
        let lua = Lua::new();
        let snapshot = Snapshot::builder()
            .snapshot_id("snap-abc")
            .volume_id("vol-abc")
            .state(SnapshotState::Completed)
            .volume_size(8)
            .encrypted(true)
            .start_time(aws_smithy_types::DateTime::from_secs(1_700_000_000))
            .build();

        let t = snapshot_to_table(&lua, snapshot).unwrap();

        assert_eq!(t.get::<String>("snapshot_id").unwrap(), "snap-abc");
        assert_eq!(t.get::<String>("volume_id").unwrap(), "vol-abc");
        assert_eq!(t.get::<String>("state").unwrap(), "completed");
        assert_eq!(t.get::<i32>("volume_size").unwrap(), 8);
        assert!(t.get::<bool>("encrypted").unwrap());
        assert_eq!(
            t.get::<String>("start_time").unwrap(),
            "2023-11-14T22:13:20Z"
        );

        assert_eq!(t.get::<Table>("tags").unwrap().raw_len(), 0);
    }

    #[test]
    fn converts_state_change_both_directions() {
        let lua = Lua::new();
        let change = InstanceStateChange::builder()
            .instance_id("i-abc")
            .previous_state(
                InstanceState::builder()
                    .name(InstanceStateName::Running)
                    .code(16)
                    .build(),
            )
            .current_state(
                InstanceState::builder()
                    .name(InstanceStateName::ShuttingDown)
                    .code(32)
                    .build(),
            )
            .build();

        let t = state_change_to_table(&lua, change).unwrap();

        assert_eq!(t.get::<String>("instance_id").unwrap(), "i-abc");
        assert_eq!(t.get::<String>("previous_state").unwrap(), "running");
        assert_eq!(t.get::<i32>("previous_state_code").unwrap(), 16);
        assert_eq!(t.get::<String>("current_state").unwrap(), "shutting-down");
        assert_eq!(t.get::<i32>("current_state_code").unwrap(), 32);
    }

    #[test]
    fn force_is_rejected_off_stop() {
        assert!(stop_only(Lifecycle::Stop, "force").is_ok());

        let err = stop_only(Lifecycle::Terminate, "force").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("terminate_instances"), "{msg}");
        assert!(msg.contains("stop_instances only"), "{msg}");
    }

    #[test]
    fn dry_run_refusal_is_a_success_but_unauthorized_is_not() {
        use aws_smithy_types::error::ErrorMetadata;

        let dry_run = ErrorMetadata::builder().code("DryRunOperation").build();
        assert!(is_dry_run_success(&dry_run));

        let unauthorized = ErrorMetadata::builder()
            .code("UnauthorizedOperation")
            .build();
        assert!(!is_dry_run_success(&unauthorized));
    }

    #[test]
    fn builds_filters_with_several_values() {
        let filters = build_filters(vec![(
            "instance-state-name".to_string(),
            vec!["running".to_string(), "stopped".to_string()],
        )]);

        assert_eq!(filters.len(), 1);
        assert_eq!(filters[0].name(), Some("instance-state-name"));
        assert_eq!(filters[0].values(), ["running", "stopped"]);
    }

    #[test]
    fn instance_status_tag_helpers_build_ec2_filters() {
        let lua = Lua::new();
        let ud = lua
            .create_userdata(DescribeInstanceStatus {
                client: Client::new(
                    &aws_config::SdkConfig::builder()
                        .behavior_version(aws_config::BehaviorVersion::latest())
                        .build(),
                ),
                state: Arc::new(Mutex::new(DescribeInstanceStatusState::default())),
            })
            .unwrap();
        lua.globals().raw_set("status", ud.clone()).unwrap();

        lua.load(r#"status:name("web"):tag("Env", "prod"):tag_key("Owner")"#)
            .exec()
            .unwrap();

        let filters = ud
            .borrow::<DescribeInstanceStatus>()
            .unwrap()
            .state
            .lock()
            .unwrap()
            .filters
            .clone();

        assert_eq!(
            filters,
            vec![
                ("tag:Name".to_string(), vec!["web".to_string()]),
                ("tag:Env".to_string(), vec!["prod".to_string()]),
                ("tag-key".to_string(), vec!["Owner".to_string()]),
            ]
        );
    }

    #[test]
    fn map_tags_carry_key_and_value() {
        let lua = Lua::new();
        let t = lua.create_table().unwrap();
        t.raw_set("Env", "prod").unwrap();

        let specs = value_to_tag_specs(Value::Table(t), false, "create_tags").unwrap();

        assert_eq!(
            specs,
            vec![TagSpec {
                key: "Env".to_string(),
                value: Some("prod".to_string()),
            }]
        );

        let tags = build_tags(specs);
        assert_eq!(tags[0].key(), Some("Env"));
        assert_eq!(tags[0].value(), Some("prod"));
    }

    #[test]
    fn array_tags_are_key_only() {
        let lua = Lua::new();
        let t = lua.create_table().unwrap();
        t.raw_set(1, "Env").unwrap();
        t.raw_set(2, "Name").unwrap();

        let specs = value_to_tag_specs(Value::Table(t), true, "delete_tags").unwrap();

        assert_eq!(
            specs,
            vec![
                TagSpec {
                    key: "Env".to_string(),
                    value: None
                },
                TagSpec {
                    key: "Name".to_string(),
                    value: None
                },
            ]
        );

        let tags = build_tags(specs);
        assert_eq!(tags[0].key(), Some("Env"));
        assert_eq!(tags[0].value(), None);
        assert_eq!(tags[1].key(), Some("Name"));
        assert_eq!(tags[1].value(), None);
    }

    #[test]
    fn mixed_tags_keep_both_forms() {
        let lua = Lua::new();
        let t = lua.create_table().unwrap();
        t.raw_set(1, "Name").unwrap();
        t.raw_set("Env", "prod").unwrap();

        let mut specs = value_to_tag_specs(Value::Table(t), true, "delete_tags").unwrap();
        specs.sort_by(|a, b| a.key.cmp(&b.key));

        assert_eq!(
            specs,
            vec![
                TagSpec {
                    key: "Env".to_string(),
                    value: Some("prod".to_string()),
                },
                TagSpec {
                    key: "Name".to_string(),
                    value: None,
                },
            ]
        );
    }

    #[test]
    fn create_rejects_key_only_tags() {
        let lua = Lua::new();
        let t = lua.create_table().unwrap();
        t.raw_set(1, "Env").unwrap();

        let err = value_to_tag_specs(Value::Table(t), false, "create_tags").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("create_tags"), "{msg}");
        assert!(msg.contains("[key] = value"), "{msg}");
    }

    #[test]
    fn rejects_non_table_tag_set() {
        let err = value_to_tag_specs(Value::Integer(1), true, "delete_tags").unwrap_err();
        assert!(err.to_string().contains("expected a table of tags"));
    }

    #[test]
    fn tag_request_needs_a_resource_id() {
        let state = TagState {
            resources: Vec::new(),
            tags: Some(vec![TagSpec {
                key: "Env".to_string(),
                value: Some("prod".to_string()),
            }]),
            dry_run: false,
        };

        let err = check_tag_request(TagAction::Create, &state).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("create_tags"), "{msg}");
        assert!(msg.contains("at least one resource id"), "{msg}");
    }

    #[test]
    fn absent_tag_set_is_rejected_for_both_reasons() {
        let state = TagState {
            resources: vec!["i-abc".to_string()],
            tags: None,
            dry_run: false,
        };

        let create = check_tag_request(TagAction::Create, &state)
            .unwrap_err()
            .to_string();
        assert!(create.contains("create_tags"), "{create}");
        assert!(create.contains("at least one tag"), "{create}");

        let delete = check_tag_request(TagAction::Delete, &state)
            .unwrap_err()
            .to_string();
        assert!(delete.contains("delete_tags"), "{delete}");
        assert!(delete.contains("':tags()'"), "{delete}");
    }

    #[test]
    fn empty_tag_set_is_rejected_on_both() {
        let state = TagState {
            resources: vec!["i-abc".to_string()],
            tags: Some(Vec::new()),
            dry_run: false,
        };

        assert!(check_tag_request(TagAction::Create, &state).is_err());
        assert!(check_tag_request(TagAction::Delete, &state).is_err());
    }

    #[test]
    fn empty_ids_and_numeric_tag_keys_are_rejected() {
        let lua = Lua::new();
        let t = lua.create_table().unwrap();
        assert!(string_list("ec2:ids", Value::Table(t)).is_err());
        let t = lua.create_table().unwrap();
        t.raw_set(1, 123).unwrap();
        assert!(value_to_tag_specs(Value::Table(t), true, "delete_tags").is_err());
    }

    #[test]
    fn dry_run_answer_is_flagged_with_empty_data() {
        let lua = Lua::new();
        let mv = dry_run_ok(&lua).unwrap().into_vec();
        let Value::Table(env) = &mv[0] else { panic!() };
        assert!(env.raw_get::<bool>("dry_run").unwrap());
        assert!(matches!(mv[1], Value::Table(_)));
    }

    #[test]
    fn empty_status_lists_are_array_marked() {
        let lua = Lua::new();
        let s = aws_sdk_ec2::types::InstanceStatus::builder().build();
        let t = instance_status_to_table(&lua, s).unwrap();
        let events: Table = t.raw_get("events").unwrap();
        assert!(events.metatable() == Some(mlua::LuaSerdeExt::array_metatable(&lua)));
    }
}
