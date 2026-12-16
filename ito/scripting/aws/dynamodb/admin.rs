use crate::scripting::args::{LuaExt, Methods};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::error::SdkError;
use aws_sdk_dynamodb::operation::create_table::CreateTableInput;
use aws_sdk_dynamodb::types::{
    AttributeDefinition, BillingMode, GlobalSecondaryIndex, KeySchemaElement, KeyType,
    LocalSecondaryIndex, Projection, ProjectionType, ProvisionedThroughput, ScalarAttributeType,
    TableDescription, TableStatus, TimeToLiveDescription, TimeToLiveSpecification,
    TimeToLiveStatus,
};
use mlua::{AnyUserData, Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value};

use super::{ClientSource, answer, table_name};
use crate::scripting::aws::{BoxError, err_in, format_error_chain, non_empty, respond};
use crate::scripting::time::parse_delta_value;

const DEFAULT_WAIT_SECS: f64 = 600.0;

const POLL_INTERVAL: Duration = Duration::from_secs(2);

const MAX_GSI: usize = 20;
const MAX_LSI: usize = 5;

fn fail(ctx: &str, e: impl Into<BoxError>) -> mlua::Error {
    err_in(ctx, format_error_chain(&e.into()))
}

fn wait_secs(ctx: &str, v: Option<Value>) -> LuaResult<f64> {
    let secs = match v {
        None | Some(Value::Nil) => return Ok(DEFAULT_WAIT_SECS),
        Some(v) => parse_delta_value(&v, ctx)?,
    };
    if secs <= 0.0 {
        return Err(err_in(
            ctx,
            format!("timeout must be positive, got {secs}s"),
        ));
    }
    Ok(secs)
}

async fn poll_until<F, Fut>(
    ctx: &str,
    what: &str,
    timeout: f64,
    interval: Duration,
    mut probe: F,
) -> LuaResult<()>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = LuaResult<bool>>,
{
    let start = tokio::time::Instant::now();
    let limit = Duration::from_secs_f64(timeout);
    loop {
        if probe().await? {
            return Ok(());
        }
        if start.elapsed() + interval > limit {
            return Err(err_in(
                ctx,
                format!("timed out after {timeout}s waiting for {what}"),
            ));
        }
        tokio::time::sleep(interval).await;
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Key {
    name: String,
    ty: ScalarAttributeType,
}

#[derive(Clone, Debug, PartialEq)]
enum Billing {
    OnDemand,
    Provisioned { read: i64, write: i64 },
}

#[derive(Clone, Debug, PartialEq)]
enum Proj {
    All,
    KeysOnly,
    Include(Vec<String>),
}

#[derive(Clone, Debug)]
struct IndexSpec {
    name: String,

    hash: Option<Key>,
    range: Option<Key>,
    projection: Proj,
}

#[derive(Default, Clone)]
struct CreateState {
    hash: Option<Key>,
    range: Option<Key>,
    billing: Option<Billing>,
    gsis: Vec<IndexSpec>,
    lsis: Vec<IndexSpec>,
    wait: Option<f64>,
}

fn scalar_type(ctx: &str, ty: &str) -> LuaResult<ScalarAttributeType> {
    match ty {
        "S" => Ok(ScalarAttributeType::S),
        "N" => Ok(ScalarAttributeType::N),
        "B" => Ok(ScalarAttributeType::B),
        other => Err(err_in(
            ctx,
            format!("key type must be \"S\", \"N\" or \"B\", got '{other}'"),
        )),
    }
}

fn key(ctx: &str, name: String, ty: &str) -> LuaResult<Key> {
    Ok(Key {
        name: non_empty(ctx, name)?,
        ty: scalar_type(ctx, ty)?,
    })
}

fn index_name(ctx: &str, name: String) -> LuaResult<String> {
    let name = non_empty(ctx, name)?;
    let ok = (3..=255).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    if !ok {
        return Err(err_in(
            ctx,
            format!(
                "'{name}' is not a valid index name (3–255 characters of letters, digits, \
                 '_', '.' and '-')"
            ),
        ));
    }
    Ok(name)
}

fn key_pair(ctx: &str, field: &str, v: Value) -> LuaResult<Key> {
    let Value::Table(t) = v else {
        return Err(err_in(
            ctx,
            format!(
                "'{field}' must be a pair like {{ \"name\", \"S\" }}, got {}",
                v.type_name()
            ),
        ));
    };
    let bad = || {
        err_in(
            ctx,
            format!("'{field}' must be a pair like {{ \"name\", \"S\" }}"),
        )
    };
    if t.raw_len() != 2 {
        return Err(bad());
    }
    let (Value::String(n), Value::String(ty)) = (t.raw_get(1)?, t.raw_get(2)?) else {
        return Err(bad());
    };
    key(ctx, n.to_str()?.to_string(), &ty.to_str()?)
}

fn projection_value(ctx: &str, v: Value) -> LuaResult<Proj> {
    match v {
        Value::Nil => Ok(Proj::All),
        Value::String(s) => match &*s.to_str()? {
            "ALL" => Ok(Proj::All),
            "KEYS_ONLY" => Ok(Proj::KeysOnly),
            other => Err(err_in(
                ctx,
                format!(
                    "projection must be \"ALL\", \"KEYS_ONLY\" or an array of attribute names, \
                     got '{other}'"
                ),
            )),
        },
        Value::Table(_) => Ok(Proj::Include(crate::scripting::aws::string_list(
            &format!("{ctx} projection"),
            v,
        )?)),
        other => Err(err_in(
            ctx,
            format!(
                "projection must be a string or an array of attribute names, got {}",
                other.type_name()
            ),
        )),
    }
}

fn index_spec(ctx: &str, name: String, spec: Table, gsi: bool) -> LuaResult<IndexSpec> {
    let allowed: &[&str] = if gsi {
        &["hash", "range", "projection"]
    } else {
        &["range", "projection"]
    };
    for pair in spec.pairs::<Value, Value>() {
        let (k, _) = pair?;
        match k {
            Value::String(s) if allowed.contains(&&*s.to_str()?) => {}
            other => {
                let shown = match &other {
                    Value::String(s) => s.to_str()?.to_string(),
                    o => o.type_name().to_string(),
                };
                return Err(err_in(
                    ctx,
                    format!(
                        "unknown field '{shown}' (expected one of: {})",
                        allowed.join(", ")
                    ),
                ));
            }
        }
    }
    let name = index_name(ctx, name)?;
    let hash = if gsi {
        match spec.raw_get::<Value>("hash")? {
            Value::Nil => return Err(err_in(ctx, "'hash' is required: { \"name\", \"S\" }")),
            v => Some(key_pair(ctx, "hash", v)?),
        }
    } else {
        None
    };
    let range = match spec.raw_get::<Value>("range")? {
        Value::Nil if !gsi => return Err(err_in(ctx, "'range' is required: { \"name\", \"S\" }")),
        Value::Nil => None,
        v => Some(key_pair(ctx, "range", v)?),
    };
    let projection = projection_value(ctx, spec.raw_get("projection")?)?;
    Ok(IndexSpec {
        name,
        hash,
        range,
        projection,
    })
}

fn sdk_projection(p: &Proj) -> Projection {
    match p {
        Proj::All => Projection::builder()
            .projection_type(ProjectionType::All)
            .build(),
        Proj::KeysOnly => Projection::builder()
            .projection_type(ProjectionType::KeysOnly)
            .build(),
        Proj::Include(attrs) => Projection::builder()
            .projection_type(ProjectionType::Include)
            .set_non_key_attributes(Some(attrs.clone()))
            .build(),
    }
}

fn schema_element(ctx: &str, k: &Key, kt: KeyType) -> LuaResult<KeySchemaElement> {
    KeySchemaElement::builder()
        .attribute_name(&k.name)
        .key_type(kt)
        .build()
        .map_err(|e| fail(ctx, e))
}

fn throughput(ctx: &str, read: i64, write: i64) -> LuaResult<ProvisionedThroughput> {
    ProvisionedThroughput::builder()
        .read_capacity_units(read)
        .write_capacity_units(write)
        .build()
        .map_err(|e| fail(ctx, e))
}

fn build_input(name: &str, s: &CreateState) -> LuaResult<CreateTableInput> {
    const CTX: &str = "dynamodb.create_table";
    let hash = s
        .hash
        .as_ref()
        .ok_or_else(|| err_in(CTX, "no key: call :hash_key(name, type)"))?;
    let billing = s.billing.as_ref().ok_or_else(|| {
        err_in(
            CTX,
            "no billing mode: call :on_demand() or :provisioned(read, write)",
        )
    })?;
    if s.range.as_ref().is_some_and(|r| r.name == hash.name) {
        return Err(err_in(
            CTX,
            format!("range key '{}' is also the hash key", hash.name),
        ));
    }

    let mut attrs: Vec<Key> = Vec::new();
    let mut note = |k: &Key| -> LuaResult<()> {
        match attrs.iter().find(|a| a.name == k.name) {
            Some(a) if a.ty != k.ty => Err(err_in(
                CTX,
                format!(
                    "attribute '{}' is declared as {} and as {}",
                    k.name,
                    a.ty.as_str(),
                    k.ty.as_str()
                ),
            )),
            Some(_) => Ok(()),
            None => {
                attrs.push(k.clone());
                Ok(())
            }
        }
    };

    let mut key_schema = vec![schema_element(CTX, hash, KeyType::Hash)?];
    note(hash)?;
    if let Some(r) = &s.range {
        key_schema.push(schema_element(CTX, r, KeyType::Range)?);
        note(r)?;
    }

    let table_tp = match billing {
        Billing::Provisioned { read, write } => Some(throughput(CTX, *read, *write)?),
        Billing::OnDemand => None,
    };

    let mut gsis = Vec::new();
    for g in &s.gsis {
        let h = g.hash.as_ref().expect("a GSI always has a hash key");
        let mut ks = vec![schema_element(CTX, h, KeyType::Hash)?];
        note(h)?;
        if let Some(r) = &g.range {
            ks.push(schema_element(CTX, r, KeyType::Range)?);
            note(r)?;
        }
        gsis.push(
            GlobalSecondaryIndex::builder()
                .index_name(&g.name)
                .set_key_schema(Some(ks))
                .projection(sdk_projection(&g.projection))
                .set_provisioned_throughput(table_tp.clone())
                .build()
                .map_err(|e| fail(CTX, e))?,
        );
    }

    let mut lsis = Vec::new();
    if !s.lsis.is_empty() && s.range.is_none() {
        return Err(err_in(
            CTX,
            "a local secondary index needs the table to have a range key (:range_key)",
        ));
    }
    for l in &s.lsis {
        let r = l.range.as_ref().expect("an LSI always has a range key");
        note(r)?;
        lsis.push(
            LocalSecondaryIndex::builder()
                .index_name(&l.name)
                .set_key_schema(Some(vec![
                    schema_element(CTX, hash, KeyType::Hash)?,
                    schema_element(CTX, r, KeyType::Range)?,
                ]))
                .projection(sdk_projection(&l.projection))
                .build()
                .map_err(|e| fail(CTX, e))?,
        );
    }

    let attribute_definitions = attrs
        .iter()
        .map(|k| {
            AttributeDefinition::builder()
                .attribute_name(&k.name)
                .attribute_type(k.ty.clone())
                .build()
                .map_err(|e| fail(CTX, e))
        })
        .collect::<LuaResult<Vec<_>>>()?;

    CreateTableInput::builder()
        .table_name(name)
        .set_attribute_definitions(Some(attribute_definitions))
        .set_key_schema(Some(key_schema))
        .billing_mode(match billing {
            Billing::OnDemand => BillingMode::PayPerRequest,
            Billing::Provisioned { .. } => BillingMode::Provisioned,
        })
        .set_provisioned_throughput(table_tp)
        .set_global_secondary_indexes((!gsis.is_empty()).then_some(gsis))
        .set_local_secondary_indexes((!lsis.is_empty()).then_some(lsis))
        .build()
        .map_err(|e| fail(CTX, e))
}

fn is_ready(d: &TableDescription) -> bool {
    d.table_status == Some(TableStatus::Active)
        && d.global_secondary_indexes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .all(|g| {
                g.index_status
                    .as_ref()
                    .is_none_or(|s| s.as_str() == "ACTIVE")
            })
}

fn summary(lua: &Lua, d: &TableDescription) -> LuaResult<Table> {
    let t = lua.create_table()?;
    if let Some(v) = &d.table_name {
        t.raw_set("name", v.as_str())?;
    }
    if let Some(v) = &d.table_status {
        t.raw_set("status", v.as_str())?;
    }
    if let Some(v) = &d.table_arn {
        t.raw_set("arn", v.as_str())?;
    }
    Ok(t)
}

struct CreateTable {
    client: Client,
    name: String,
    state: Arc<Mutex<CreateState>>,
}

impl CreateTable {
    fn with<R>(ud: &AnyUserData, f: impl FnOnce(&mut CreateState) -> LuaResult<R>) -> LuaResult<R> {
        let this = ud.borrow::<Self>()?;
        let mut st = this.state.lock().unwrap();
        f(&mut st)
    }
}

impl UserData for CreateTable {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.create_table");
        methods.add_function(
            "hash_key",
            |_, (ud, name, ty): (AnyUserData, String, String)| {
                let k = key("dynamodb.create_table:hash_key", name, &ty)?;
                Self::with(&ud, |s| {
                    s.hash = Some(k);
                    Ok(())
                })?;
                Ok(ud)
            },
        );
        methods.add_function(
            "range_key",
            |_, (ud, name, ty): (AnyUserData, String, String)| {
                let k = key("dynamodb.create_table:range_key", name, &ty)?;
                Self::with(&ud, |s| {
                    s.range = Some(k);
                    Ok(())
                })?;
                Ok(ud)
            },
        );

        methods.add_function("on_demand", |_, ud: AnyUserData| {
            Self::with(&ud, |s| {
                s.billing = Some(Billing::OnDemand);
                Ok(())
            })?;
            Ok(ud)
        });
        methods.add_function(
            "provisioned",
            |_, (ud, read, write): (AnyUserData, i64, i64)| {
                for (what, n) in [("read", read), ("write", write)] {
                    if n < 1 {
                        return Err(err_in(
                            "dynamodb.create_table:provisioned",
                            format!("{what} capacity must be at least 1, got {n}"),
                        ));
                    }
                }
                Self::with(&ud, |s| {
                    s.billing = Some(Billing::Provisioned { read, write });
                    Ok(())
                })?;
                Ok(ud)
            },
        );

        methods.add_function(
            "gsi",
            |_, (ud, name, spec): (AnyUserData, String, Table)| {
                let ctx = "dynamodb.create_table:gsi";
                let idx = index_spec(ctx, name, spec, true)?;
                Self::with(&ud, |s| {
                    if s.gsis.len() >= MAX_GSI {
                        return Err(err_in(
                            ctx,
                            format!("at most {MAX_GSI} global secondary indexes"),
                        ));
                    }
                    if s.gsis.iter().chain(&s.lsis).any(|i| i.name == idx.name) {
                        return Err(err_in(
                            ctx,
                            format!("index '{}' is already declared", idx.name),
                        ));
                    }
                    s.gsis.push(idx);
                    Ok(())
                })?;
                Ok(ud)
            },
        );

        methods.add_function(
            "lsi",
            |_, (ud, name, spec): (AnyUserData, String, Table)| {
                let ctx = "dynamodb.create_table:lsi";
                let idx = index_spec(ctx, name, spec, false)?;
                Self::with(&ud, |s| {
                    if s.lsis.len() >= MAX_LSI {
                        return Err(err_in(
                            ctx,
                            format!("at most {MAX_LSI} local secondary indexes"),
                        ));
                    }
                    if s.gsis.iter().chain(&s.lsis).any(|i| i.name == idx.name) {
                        return Err(err_in(
                            ctx,
                            format!("index '{}' is already declared", idx.name),
                        ));
                    }
                    s.lsis.push(idx);
                    Ok(())
                })?;
                Ok(ud)
            },
        );
        methods.add_function("wait", |_, (ud, timeout): (AnyUserData, Option<Value>)| {
            let secs = wait_secs("dynamodb.create_table:wait", timeout)?;
            Self::with(&ud, |s| {
                s.wait = Some(secs);
                Ok(())
            })?;
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            const CTX: &str = "dynamodb.create_table";
            let (client, name, state) = {
                let this = ud.borrow::<Self>()?;
                let state = this.state.lock().unwrap().clone();
                (this.client.clone(), this.name.clone(), state)
            };
            let input = build_input(&name, &state)?;
            let created = client
                .create_table()
                .set_table_name(input.table_name)
                .set_attribute_definitions(input.attribute_definitions)
                .set_key_schema(input.key_schema)
                .set_billing_mode(input.billing_mode)
                .set_provisioned_throughput(input.provisioned_throughput)
                .set_global_secondary_indexes(input.global_secondary_indexes)
                .set_local_secondary_indexes(input.local_secondary_indexes)
                .send()
                .await;
            let mut desc = match created {
                Ok(out) => out
                    .table_description
                    .unwrap_or_else(|| TableDescription::builder().build()),
                Err(SdkError::ServiceError(e)) if e.err().is_resource_in_use_exception() => {
                    return answer(&lua, "ResourceInUse");
                }
                Err(e) => return Err(fail(CTX, e)),
            };

            if let Some(timeout) = state.wait {
                let slot: Arc<Mutex<Option<TableDescription>>> = Arc::default();
                poll_until(
                    CTX,
                    &format!("table '{name}' to become ACTIVE"),
                    timeout,
                    POLL_INTERVAL,
                    || {
                        let (client, name, slot) = (client.clone(), name.clone(), slot.clone());
                        async move {
                            match client.describe_table().table_name(&name).send().await {
                                Ok(out) => {
                                    let d = out
                                        .table
                                        .unwrap_or_else(|| TableDescription::builder().build());
                                    let ready = is_ready(&d);
                                    *slot.lock().unwrap() = Some(d);
                                    Ok(ready)
                                }

                                Err(SdkError::ServiceError(e))
                                    if e.err().is_resource_not_found_exception() =>
                                {
                                    Ok(false)
                                }
                                Err(e) => Err(fail(CTX, e)),
                            }
                        }
                    },
                )
                .await?;
                if let Some(d) = slot.lock().unwrap().take() {
                    desc = d;
                }
            }
            respond(&lua, true, Value::Table(summary(&lua, &desc)?))
        });
    }
}

struct DeleteTable {
    client: Client,
    name: String,
    wait: Arc<Mutex<Option<f64>>>,
}

impl UserData for DeleteTable {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.delete_table");
        methods.add_function("wait", |_, (ud, timeout): (AnyUserData, Option<Value>)| {
            let secs = wait_secs("dynamodb.delete_table:wait", timeout)?;
            *ud.borrow::<Self>()?.wait.lock().unwrap() = Some(secs);
            Ok(ud)
        });

        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            const CTX: &str = "dynamodb.delete_table";
            let (client, name, wait) = {
                let this = ud.borrow::<Self>()?;
                let wait = *this.wait.lock().unwrap();
                (this.client.clone(), this.name.clone(), wait)
            };
            let desc = match client.delete_table().table_name(&name).send().await {
                Ok(out) => out
                    .table_description
                    .unwrap_or_else(|| TableDescription::builder().build()),
                Err(SdkError::ServiceError(e)) if e.err().is_resource_not_found_exception() => {
                    return answer(&lua, "ResourceNotFound");
                }

                Err(SdkError::ServiceError(e)) if e.err().is_resource_in_use_exception() => {
                    return answer(&lua, "ResourceInUse");
                }
                Err(e) => return Err(fail(CTX, e)),
            };
            let out = summary(&lua, &desc)?;
            if out.raw_get::<Value>("name")?.is_nil() {
                out.raw_set("name", name.as_str())?;
            }
            if let Some(timeout) = wait {
                poll_until(
                    CTX,
                    &format!("table '{name}' to be deleted"),
                    timeout,
                    POLL_INTERVAL,
                    || {
                        let (client, name) = (client.clone(), name.clone());
                        async move {
                            match client.describe_table().table_name(&name).send().await {
                                Ok(_) => Ok(false),
                                Err(SdkError::ServiceError(e))
                                    if e.err().is_resource_not_found_exception() =>
                                {
                                    Ok(true)
                                }
                                Err(e) => Err(fail(CTX, e)),
                            }
                        }
                    },
                )
                .await?;
                out.raw_set("status", "DELETED")?;
            }
            respond(&lua, true, Value::Table(out))
        });
    }
}

struct Ttl {
    status: String,
    attribute: Option<String>,
}

impl Ttl {
    fn enabled(&self) -> bool {
        matches!(self.status.as_str(), "ENABLED" | "ENABLING")
    }

    fn to_lua(&self, lua: &Lua) -> LuaResult<Table> {
        let t = lua.create_table()?;
        t.raw_set("status", self.status.as_str())?;
        t.raw_set("enabled", self.enabled())?;
        if let Some(a) = &self.attribute {
            t.raw_set("attribute", a.as_str())?;
        }
        Ok(t)
    }
}

fn disable_target(t: &Ttl) -> Option<&str> {
    if t.enabled() {
        t.attribute.as_deref()
    } else {
        None
    }
}

async fn read_ttl(client: &Client, name: &str, ctx: &str) -> LuaResult<Option<Ttl>> {
    match client.describe_time_to_live().table_name(name).send().await {
        Ok(out) => {
            let d = out
                .time_to_live_description
                .unwrap_or_else(|| TimeToLiveDescription::builder().build());
            Ok(Some(Ttl {
                status: d
                    .time_to_live_status
                    .as_ref()
                    .map_or("DISABLED", TimeToLiveStatus::as_str)
                    .to_string(),
                attribute: d.attribute_name,
            }))
        }
        Err(SdkError::ServiceError(e)) if e.err().is_resource_not_found_exception() => Ok(None),
        Err(e) => Err(fail(ctx, e)),
    }
}

struct DescribeTtl {
    client: Client,
    name: String,
}

impl UserData for DescribeTtl {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.describe_ttl");
        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            let (client, name) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.name.clone())
            };
            match read_ttl(&client, &name, "dynamodb.describe_ttl").await? {
                Some(t) => respond(&lua, true, Value::Table(t.to_lua(&lua)?)),
                None => answer(&lua, "ResourceNotFound"),
            }
        });
    }
}

struct UpdateTtl {
    client: Client,
    name: String,
    attribute: String,
}

impl UserData for UpdateTtl {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.update_ttl");
        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            const CTX: &str = "dynamodb.update_ttl";
            let (client, name, attribute) = {
                let this = ud.borrow::<Self>()?;
                (
                    this.client.clone(),
                    this.name.clone(),
                    this.attribute.clone(),
                )
            };
            let spec = TimeToLiveSpecification::builder()
                .enabled(true)
                .attribute_name(&attribute)
                .build()
                .map_err(|e| fail(CTX, e))?;
            match client
                .update_time_to_live()
                .table_name(&name)
                .time_to_live_specification(spec)
                .send()
                .await
            {
                Ok(_) => {
                    let t = Ttl {
                        status: "ENABLING".into(),
                        attribute: Some(attribute),
                    };
                    respond(&lua, true, Value::Table(t.to_lua(&lua)?))
                }
                Err(SdkError::ServiceError(e)) if e.err().is_resource_not_found_exception() => {
                    answer(&lua, "ResourceNotFound")
                }
                Err(e) => Err(fail(CTX, e)),
            }
        });
    }
}

struct DisableTtl {
    client: Client,
    name: String,
}

impl UserData for DisableTtl {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "dynamodb.disable_ttl");
        methods.add_async_function("send", |lua, ud: AnyUserData| async move {
            const CTX: &str = "dynamodb.disable_ttl";
            let (client, name) = {
                let this = ud.borrow::<Self>()?;
                (this.client.clone(), this.name.clone())
            };
            let Some(current) = read_ttl(&client, &name, CTX).await? else {
                return answer(&lua, "ResourceNotFound");
            };
            let status = match disable_target(&current) {
                None => current.status.clone(),
                Some(attribute) => {
                    let spec = TimeToLiveSpecification::builder()
                        .enabled(false)
                        .attribute_name(attribute)
                        .build()
                        .map_err(|e| fail(CTX, e))?;
                    match client
                        .update_time_to_live()
                        .table_name(&name)
                        .time_to_live_specification(spec)
                        .send()
                        .await
                    {
                        Ok(_) => "DISABLING".to_string(),
                        Err(SdkError::ServiceError(e))
                            if e.err().is_resource_not_found_exception() =>
                        {
                            return answer(&lua, "ResourceNotFound");
                        }
                        Err(e) => return Err(fail(CTX, e)),
                    }
                }
            };
            let t = Ttl {
                status,
                attribute: current.attribute,
            };
            respond(&lua, true, Value::Table(t.to_lua(&lua)?))
        });
    }
}

pub(crate) fn register(lua: &Lua, exports: &Table, source: &ClientSource) -> LuaResult<()> {
    let c = source.clone();
    exports.raw_set(
        "create_table",
        lua.async_function("dynamodb.create_table", move |_, name: String| {
            let c = c.clone();
            async move {
                let name = table_name("dynamodb.create_table", name)?;
                Ok(CreateTable {
                    client: c.dynamodb().await,
                    name,
                    state: Arc::new(Mutex::new(CreateState::default())),
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "delete_table",
        lua.async_function("dynamodb.delete_table", move |_, name: String| {
            let c = c.clone();
            async move {
                let name = table_name("dynamodb.delete_table", name)?;
                Ok(DeleteTable {
                    client: c.dynamodb().await,
                    name,
                    wait: Arc::default(),
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "update_ttl",
        lua.async_function(
            "dynamodb.update_ttl",
            move |_, (name, attribute): (String, String)| {
                let c = c.clone();
                async move {
                    let name = table_name("dynamodb.update_ttl", name)?;
                    let attribute = non_empty("dynamodb.update_ttl", attribute)?;
                    Ok(UpdateTtl {
                        client: c.dynamodb().await,
                        name,
                        attribute,
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "disable_ttl",
        lua.async_function("dynamodb.disable_ttl", move |_, name: String| {
            let c = c.clone();
            async move {
                let name = table_name("dynamodb.disable_ttl", name)?;
                Ok(DisableTtl {
                    client: c.dynamodb().await,
                    name,
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "describe_ttl",
        lua.async_function("dynamodb.describe_ttl", move |_, name: String| {
            let c = c.clone();
            async move {
                let name = table_name("dynamodb.describe_ttl", name)?;
                Ok(DescribeTtl {
                    client: c.dynamodb().await,
                    name,
                })
            }
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_dynamodb::types::{GlobalSecondaryIndexDescription, IndexStatus};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn explicit() -> ClientSource {
        let config = aws_config::SdkConfig::builder()
            .behavior_version(aws_config::BehaviorVersion::latest())
            .region(aws_config::Region::new("eu-west-1"))
            .build();
        ClientSource::Explicit {
            config: Rc::new(config),
            path_style: false,
        }
    }

    fn eval<T: mlua::FromLuaMulti + 'static>(src: &'static str) -> LuaResult<T> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async {
            let lua = Lua::new();
            let ddb = lua.create_table()?;
            register(&lua, &ddb, &explicit())?;
            lua.globals().set("ddb", ddb)?;
            lua.load(src).eval_async::<T>().await
        })
    }

    fn err(src: &'static str) -> String {
        eval::<Value>(src).unwrap_err().to_string()
    }

    fn k(name: &str, ty: ScalarAttributeType) -> Key {
        Key {
            name: name.into(),
            ty,
        }
    }

    fn base() -> CreateState {
        CreateState {
            hash: Some(k("pk", ScalarAttributeType::S)),
            billing: Some(Billing::OnDemand),
            ..Default::default()
        }
    }

    #[test]
    fn entry_calls_validate_names_and_carry_their_prefix() {
        for (src, want) in [
            ("return ddb.create_table('x')", "dynamodb.create_table:"),
            ("return ddb.create_table('a b')", "dynamodb.create_table:"),
            ("return ddb.delete_table('')", "dynamodb.delete_table:"),
            ("return ddb.update_ttl('x', 'a')", "dynamodb.update_ttl:"),
            ("return ddb.update_ttl('users', '')", "dynamodb.update_ttl:"),
            ("return ddb.disable_ttl('x')", "dynamodb.disable_ttl:"),
            ("return ddb.describe_ttl('x')", "dynamodb.describe_ttl:"),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }
        assert!(!err("return ddb.update_ttl('users')").is_empty());
    }

    #[test]
    fn create_table_setters_chain_on_one_mutable_handle() {
        assert!(
            eval::<bool>(
                r#"
                local b = ddb.create_table("users")
                return b:hash_key("id", "S") == b
                   and b:range_key("ts", "N") == b
                   and b:on_demand() == b
                   and b:provisioned(5, 5) == b
                   and b:gsi("by-email", { hash = { "email", "S" } }) == b
                   and b:lsi("by-ts", { range = { "ts2", "N" } }) == b
                   and b:wait("5m") == b
                   and b:wait() == b
                "#
            )
            .unwrap()
        );
    }

    #[test]
    fn create_table_setters_validate_immediately() {
        for (src, want) in [
            (
                "return ddb.create_table('users'):hash_key('id', 'X')",
                "key type must be",
            ),
            (
                "return ddb.create_table('users'):hash_key('id', 's')",
                "key type must be",
            ),
            (
                "return ddb.create_table('users'):hash_key('', 'S')",
                "dynamodb.create_table:hash_key",
            ),
            (
                "return ddb.create_table('users'):range_key('', 'S')",
                "dynamodb.create_table:range_key",
            ),
            (
                "return ddb.create_table('users'):range_key('a', 'Q')",
                "dynamodb.create_table:range_key",
            ),
            (
                "return ddb.create_table('users'):provisioned(0, 1)",
                "read capacity must be at least 1",
            ),
            (
                "return ddb.create_table('users'):provisioned(1, -2)",
                "write capacity must be at least 1",
            ),
            (
                "return ddb.create_table('users'):wait('soon')",
                "dynamodb.create_table:wait",
            ),
            (
                "return ddb.create_table('users'):wait(0)",
                "timeout must be positive",
            ),
            (
                "return ddb.create_table('users'):wait(true)",
                "dynamodb.create_table:wait",
            ),
            (
                "return ddb.delete_table('users'):wait('1y')",
                "dynamodb.delete_table:wait",
            ),
            (
                "return ddb.delete_table('users'):wait(-5)",
                "timeout must be positive",
            ),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn index_specs_validate_at_the_setter() {
        for (src, want) in [
            (
                "return ddb.create_table('users'):gsi('ab', { hash = {'e','S'} })",
                "valid index name",
            ),
            (
                "return ddb.create_table('users'):gsi('by-e', {})",
                "'hash' is required",
            ),
            (
                "return ddb.create_table('users'):gsi('by-e', { hash = 'e' })",
                "must be a pair",
            ),
            (
                "return ddb.create_table('users'):gsi('by-e', { hash = {'e'} })",
                "must be a pair",
            ),
            (
                "return ddb.create_table('users'):gsi('by-e', { hash = {'e','Z'} })",
                "key type must be",
            ),
            (
                "return ddb.create_table('users'):gsi('by-e', { hash = {'e','S'}, rnage = {'t','N'} })",
                "unknown field 'rnage'",
            ),
            (
                "return ddb.create_table('users'):gsi('by-e', { hash = {'e','S'}, projection = 'SOME' })",
                "projection must be",
            ),
            (
                "return ddb.create_table('users'):gsi('by-e', { hash = {'e','S'}, projection = {} })",
                "dynamodb.create_table:gsi projection",
            ),
            (
                "return ddb.create_table('users'):gsi('by-e', { hash = {'e','S'}, projection = 3 })",
                "projection must be",
            ),
            (
                "return ddb.create_table('users'):lsi('by-t', {})",
                "'range' is required",
            ),
            (
                "return ddb.create_table('users'):lsi('by-t', { hash = {'e','S'}, range = {'t','N'} })",
                "unknown field 'hash'",
            ),
            (
                "return ddb.create_table('users'):gsi('same', {hash={'a','S'}}):lsi('same', {range={'b','N'}})",
                "already declared",
            ),
            (
                "return ddb.create_table('users'):gsi('same', {hash={'a','S'}}):gsi('same', {hash={'b','S'}})",
                "already declared",
            ),
        ] {
            let e = err(src);
            assert!(e.contains(want), "{src}: {e}");
        }
    }

    #[test]
    fn index_counts_are_capped() {
        let e = err("local b = ddb.create_table('users')
             for i = 1, 21 do b:gsi('idx-' .. i, { hash = { 'a' .. i, 'S' } }) end");
        assert!(e.contains("at most 20 global"), "{e}");
        let e = err("local b = ddb.create_table('users')
             for i = 1, 6 do b:lsi('idx-' .. i, { range = { 'a' .. i, 'S' } }) end");
        assert!(e.contains("at most 5 local"), "{e}");
    }

    #[test]
    fn send_rejects_an_incomplete_request_before_any_network_access() {
        for (src, want) in [
            (
                "return ddb.create_table('users'):on_demand():send()",
                "no key",
            ),
            (
                "return ddb.create_table('users'):hash_key('id','S'):send()",
                "no billing mode",
            ),
            (
                "return ddb.create_table('users'):hash_key('id','S'):on_demand()
                    :lsi('by-t', { range = {'t','N'} }):send()",
                "needs the table to have a range key",
            ),
        ] {
            let e = err(src);
            assert!(
                e.contains("dynamodb.create_table:") && e.contains(want),
                "{src}: {e}"
            );
        }
    }

    #[test]
    fn minimal_on_demand_table() {
        let i = build_input("t1", &base()).unwrap();
        assert_eq!(i.table_name.as_deref(), Some("t1"));
        assert_eq!(i.billing_mode, Some(BillingMode::PayPerRequest));
        assert!(i.provisioned_throughput.is_none());
        let ks = i.key_schema.unwrap();
        assert_eq!(ks.len(), 1);
        assert_eq!(ks[0].attribute_name, "pk");
        assert_eq!(ks[0].key_type, KeyType::Hash);
        let ad = i.attribute_definitions.unwrap();
        assert_eq!(ad.len(), 1);
        assert_eq!(ad[0].attribute_type, ScalarAttributeType::S);
        assert!(i.global_secondary_indexes.is_none());
        assert!(i.local_secondary_indexes.is_none());
    }

    #[test]
    fn provisioned_throughput_reaches_table_and_gsis_but_not_lsis() {
        let mut s = base();
        s.range = Some(k("sk", ScalarAttributeType::N));
        s.billing = Some(Billing::Provisioned { read: 3, write: 7 });
        s.gsis.push(IndexSpec {
            name: "by-x".into(),
            hash: Some(k("x", ScalarAttributeType::B)),
            range: Some(k("y", ScalarAttributeType::N)),
            projection: Proj::KeysOnly,
        });
        s.lsis.push(IndexSpec {
            name: "by-z".into(),
            hash: None,
            range: Some(k("z", ScalarAttributeType::S)),
            projection: Proj::Include(vec!["a".into(), "b".into()]),
        });
        let i = build_input("t1", &s).unwrap();
        assert_eq!(i.billing_mode, Some(BillingMode::Provisioned));
        let tp = i.provisioned_throughput.unwrap();
        assert_eq!((tp.read_capacity_units, tp.write_capacity_units), (3, 7));

        let g = &i.global_secondary_indexes.unwrap()[0];
        assert_eq!(g.index_name, "by-x");
        let gtp = g.provisioned_throughput.as_ref().unwrap();
        assert_eq!((gtp.read_capacity_units, gtp.write_capacity_units), (3, 7));
        assert_eq!(g.key_schema.len(), 2);
        assert_eq!(
            g.projection.as_ref().unwrap().projection_type,
            Some(ProjectionType::KeysOnly)
        );

        let l = &i.local_secondary_indexes.unwrap()[0];
        assert_eq!(l.index_name, "by-z");

        assert_eq!(l.key_schema[0].attribute_name, "pk");
        assert_eq!(l.key_schema[0].key_type, KeyType::Hash);
        assert_eq!(l.key_schema[1].attribute_name, "z");
        assert_eq!(l.key_schema[1].key_type, KeyType::Range);
        let p = l.projection.as_ref().unwrap();
        assert_eq!(p.projection_type, Some(ProjectionType::Include));
        assert_eq!(
            p.non_key_attributes.as_deref(),
            Some(&["a".to_string(), "b".to_string()][..])
        );

        let names: Vec<_> = i
            .attribute_definitions
            .unwrap()
            .iter()
            .map(|a| {
                (
                    a.attribute_name.clone(),
                    a.attribute_type.as_str().to_string(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [("pk", "S"), ("sk", "N"), ("x", "B"), ("y", "N"), ("z", "S")]
                .map(|(a, b)| (a.to_string(), b.to_string()))
        );
    }

    #[test]
    fn on_demand_gsis_carry_no_throughput() {
        let mut s = base();
        s.gsis.push(IndexSpec {
            name: "by-x".into(),
            hash: Some(k("x", ScalarAttributeType::S)),
            range: None,
            projection: Proj::All,
        });
        let i = build_input("t1", &s).unwrap();
        assert!(
            i.global_secondary_indexes.unwrap()[0]
                .provisioned_throughput
                .is_none()
        );
    }

    #[test]
    fn a_shared_attribute_is_defined_once_and_conflicts_are_caught() {
        let mut s = base();
        s.range = Some(k("sk", ScalarAttributeType::S));
        s.gsis.push(IndexSpec {
            name: "by-sk".into(),
            hash: Some(k("sk", ScalarAttributeType::S)),
            range: Some(k("pk", ScalarAttributeType::S)),
            projection: Proj::All,
        });
        assert_eq!(
            build_input("t1", &s)
                .unwrap()
                .attribute_definitions
                .unwrap()
                .len(),
            2
        );

        s.gsis[0].hash = Some(k("sk", ScalarAttributeType::N));
        let e = build_input("t1", &s).unwrap_err().to_string();
        assert!(e.contains("'sk' is declared as S and as N"), "{e}");
    }

    #[test]
    fn range_key_must_differ_from_hash_key() {
        let mut s = base();
        s.range = Some(k("pk", ScalarAttributeType::S));
        let e = build_input("t1", &s).unwrap_err().to_string();
        assert!(e.contains("also the hash key"), "{e}");
    }

    #[test]
    fn later_billing_setter_wins() {
        let st = {
            let s = Arc::new(Mutex::new(base()));
            s.lock().unwrap().billing = Some(Billing::Provisioned { read: 1, write: 1 });
            s.lock().unwrap().billing = Some(Billing::OnDemand);
            s.lock().unwrap().clone()
        };
        assert_eq!(
            build_input("t1", &st).unwrap().billing_mode,
            Some(BillingMode::PayPerRequest)
        );
    }

    #[test]
    fn wait_secs_defaults_and_accepts_delta_syntax() {
        assert_eq!(wait_secs("c", None).unwrap(), DEFAULT_WAIT_SECS);
        assert_eq!(wait_secs("c", Some(Value::Nil)).unwrap(), DEFAULT_WAIT_SECS);
        assert_eq!(wait_secs("c", Some(Value::Integer(30))).unwrap(), 30.0);
        let lua = Lua::new();
        let five_min = Value::String(lua.create_string("5m").unwrap());
        assert_eq!(wait_secs("c", Some(five_min)).unwrap(), 300.0);
    }

    #[test]
    fn readiness_needs_an_active_table_and_active_indexes() {
        let gsi = |s: IndexStatus| {
            GlobalSecondaryIndexDescription::builder()
                .index_status(s)
                .build()
        };
        let t = |s: TableStatus| TableDescription::builder().table_status(s);
        assert!(is_ready(&t(TableStatus::Active).build()));
        assert!(!is_ready(&t(TableStatus::Creating).build()));
        assert!(!is_ready(&TableDescription::builder().build()));
        assert!(is_ready(
            &t(TableStatus::Active)
                .global_secondary_indexes(gsi(IndexStatus::Active))
                .build()
        ));
        assert!(!is_ready(
            &t(TableStatus::Active)
                .global_secondary_indexes(gsi(IndexStatus::Creating))
                .build()
        ));
    }

    #[tokio::test]
    async fn polling_returns_when_the_probe_succeeds() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        poll_until("c", "x", 60.0, Duration::from_millis(5), || {
            let n = c.fetch_add(1, Ordering::SeqCst) + 1;
            async move { Ok(n >= 3) }
        })
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn polling_times_out_with_a_prefixed_error() {
        let e = poll_until(
            "dynamodb.create_table",
            "table 't' to become ACTIVE",
            0.05,
            Duration::from_millis(20),
            || async { Ok(false) },
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("dynamodb.create_table: timed out after 0.05s waiting for table 't'"),
            "{e}"
        );
    }

    #[tokio::test]
    async fn polling_propagates_a_probe_error() {
        let e = poll_until("c", "x", 5.0, Duration::from_millis(5), || async {
            Err::<bool, _>(err_in("c", "boom"))
        })
        .await
        .unwrap_err()
        .to_string();
        assert!(e.contains("c: boom"), "{e}");
    }

    fn ttl(status: &str, attr: Option<&str>) -> Ttl {
        Ttl {
            status: status.into(),
            attribute: attr.map(String::from),
        }
    }

    #[test]
    fn ttl_enabled_flag_and_lua_shape() {
        assert!(ttl("ENABLED", Some("a")).enabled());
        assert!(ttl("ENABLING", Some("a")).enabled());
        assert!(!ttl("DISABLED", None).enabled());
        assert!(!ttl("DISABLING", Some("a")).enabled());

        let lua = Lua::new();
        let t = ttl("ENABLED", Some("expires")).to_lua(&lua).unwrap();
        assert_eq!(t.get::<String>("status").unwrap(), "ENABLED");
        assert!(t.get::<bool>("enabled").unwrap());
        assert_eq!(t.get::<String>("attribute").unwrap(), "expires");
        let t = ttl("DISABLED", None).to_lua(&lua).unwrap();
        assert!(!t.get::<bool>("enabled").unwrap());
        assert!(t.get::<Value>("attribute").unwrap().is_nil());
    }

    #[test]
    fn disabling_is_idempotent() {
        assert_eq!(disable_target(&ttl("ENABLED", Some("a"))), Some("a"));
        assert_eq!(disable_target(&ttl("ENABLING", Some("a"))), Some("a"));

        assert_eq!(disable_target(&ttl("DISABLED", None)), None);
        assert_eq!(disable_target(&ttl("DISABLED", Some("a"))), None);
        assert_eq!(disable_target(&ttl("DISABLING", Some("a"))), None);
    }

    #[test]
    fn builders_without_setters_expose_only_send() {
        let e = err("return ddb.describe_ttl('users'):wait()");
        assert!(!e.is_empty());
        let e = err("return ddb.update_ttl('users', 'a'):wait()");
        assert!(!e.is_empty());
    }
}
