use crate::scripting::args::{LuaExt, Methods};
use aws_sdk_s3::Client;
use aws_sdk_s3::error::SdkError;
use aws_sdk_s3::operation::get_object::GetObjectError;
use aws_sdk_s3::operation::head_bucket::HeadBucketError;
use aws_sdk_s3::operation::head_object::HeadObjectError;
use aws_sdk_s3::types::{Bucket, DeleteMarkerEntry, Object, ObjectVersion, Tag, Tagging};
use aws_smithy_types::error::metadata::ProvideErrorMetadata;
use mlua::{
    AnyUserData, Lua, LuaSerdeExt, MultiValue, Result as LuaResult, Table, UserData,
    UserDataMethods, Value,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::{
    ClientSource, StatefulBuilder, array, date_to_string, err_in, sdk_err, set_opt, stateful,
};
use crate::scripting::redirect::{
    Redirect, body_target_from_value as target_from_value, capture_to_value, open_shared_file,
    write_all_blocking,
};

fn envelope(lua: &Lua, ok: bool) -> LuaResult<Table> {
    let t = lua.create_table()?;
    t.raw_set("ok", ok)?;
    Ok(t)
}

async fn deliver_bytes(lua: &Lua, target: &Redirect, bytes: &[u8]) -> LuaResult<Value> {
    match target {
        Redirect::Capture { kind, .. } => capture_to_value(lua, *kind, bytes),
        Redirect::Null => Ok(Value::Nil),
        Redirect::File { path, file, append } => {
            let handle = open_shared_file(path, file, *append)?;
            write_all_blocking(handle, bytes.to_vec(), path).await?;
            Ok(Value::String(
                lua.create_string(path.to_string_lossy().as_bytes())?,
            ))
        }
        Redirect::Inherit(_) | Redirect::AliasStdout | Redirect::AliasStderr => {
            unreachable!("rejected by target_from_value")
        }
    }
}

fn to_json_bytes(lua: &Lua, value: &Value) -> LuaResult<Vec<u8>> {
    let json: serde_json::Value = lua.from_value(value.clone())?;
    serde_json::to_vec(&json)
        .map_err(|e| mlua::Error::runtime(format!("failed to serialize response: {e}")))
}

async fn respond(
    lua: &Lua,
    ok: bool,
    data: Value,
    target: Option<Redirect>,
) -> LuaResult<MultiValue> {
    let env = envelope(lua, ok)?;
    let second = match target {
        Some(target) if !data.is_nil() => {
            let bytes = to_json_bytes(lua, &data)?;
            deliver_bytes(lua, &target, &bytes).await?
        }
        _ => data,
    };
    Ok(MultiValue::from_vec(vec![Value::Table(env), second]))
}

fn check_max_keys(n: &i32) -> LuaResult<()> {
    if *n <= 0 {
        return Err(err_in(
            "aws.s3:max_keys",
            format!("expected a positive count, got {n}"),
        ));
    }
    Ok(())
}

struct ListBuckets {
    client: Client,
}

impl UserData for ListBuckets {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "list_buckets");
        methods.add_async_function(
            "send",
            |lua, (ud, target): (AnyUserData, Value)| async move {
                let target = target_from_value(&target)?;

                let client = ud.borrow::<Self>()?.client.clone();

                let mut stream = client.list_buckets().into_paginator().send();
                let buckets = lua.create_table()?;
                let mut idx = 0;
                while let Some(page) = stream.next().await {
                    let page = page.map_err(|e| sdk_err("list_buckets", e))?;
                    for bucket in page.buckets.unwrap_or_default() {
                        idx += 1;
                        buckets.raw_set(idx, bucket_to_table(&lua, bucket)?)?;
                    }
                }

                respond(&lua, true, Value::Table(array(&lua, buckets)), target).await
            },
        );
    }
}

fn bucket_to_table(lua: &Lua, bucket: Bucket) -> LuaResult<Table> {
    let t = lua.create_table()?;
    set_opt(&t, "name", bucket.name)?;
    set_opt(&t, "region", bucket.bucket_region)?;
    set_opt(&t, "arn", bucket.bucket_arn)?;
    set_opt(
        &t,
        "creation_date",
        bucket.creation_date.as_ref().and_then(date_to_string),
    )?;
    Ok(t)
}

#[derive(Clone)]
struct ListObjectsState {
    bucket: String,
    prefix: Option<String>,
    delimiter: Option<String>,
    start_after: Option<String>,
    max_keys: Option<i32>,
}

struct ListObjects {
    client: Client,
    state: Arc<Mutex<ListObjectsState>>,
}

stateful!(ListObjects, ListObjectsState);

impl UserData for ListObjects {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "list_objects");
        methods.add_function("prefix", |_, (ud, v): (AnyUserData, String)| {
            Self::update(ud, |s| s.prefix = Some(v))
        });

        methods.add_function("delimiter", |_, (ud, v): (AnyUserData, String)| {
            Self::update(ud, |s| s.delimiter = Some(v))
        });

        methods.add_function("start_after", |_, (ud, v): (AnyUserData, String)| {
            Self::update(ud, |s| s.start_after = Some(v))
        });

        methods.add_function("max_keys", |_, (ud, v): (AnyUserData, i32)| {
            check_max_keys(&v)?;
            Self::update(ud, |s| s.max_keys = Some(v))
        });

        methods.add_async_function(
            "send",
            |lua, (ud, target): (AnyUserData, Value)| async move {
                let target = target_from_value(&target)?;
                let (client, state) = {
                    let this = ud.borrow::<Self>()?;
                    (this.client.clone(), this.state.lock().unwrap().clone())
                };

                let mut req = client.list_objects_v2().bucket(&state.bucket);
                if let Some(v) = &state.prefix {
                    req = req.prefix(v);
                }
                if let Some(v) = &state.delimiter {
                    req = req.delimiter(v);
                }
                if let Some(v) = &state.start_after {
                    req = req.start_after(v);
                }

                if let Some(n) = state.max_keys {
                    req = req.max_keys(n.min(1000));
                }

                let objects = lua.create_table()?;
                let prefixes = lua.create_table()?;
                let mut n_objects = 0;
                let mut n_prefixes = 0;

                let mut stream = req.into_paginator().send();
                'pages: while let Some(page) = stream.next().await {
                    let page = page.map_err(|e| sdk_err("list_objects_v2", e))?;

                    for object in page.contents.unwrap_or_default() {
                        if state.max_keys.is_some_and(|max| n_objects >= max) {
                            break;
                        }
                        n_objects += 1;
                        objects.raw_set(n_objects, object_to_table(&lua, object)?)?;
                    }

                    for cp in page.common_prefixes.unwrap_or_default() {
                        if let Some(p) = cp.prefix {
                            n_prefixes += 1;
                            prefixes.raw_set(n_prefixes, p)?;
                        }
                    }
                    if state.max_keys.is_some_and(|max| n_objects >= max) {
                        break 'pages;
                    }
                }

                let data = lua.create_table()?;
                data.raw_set("objects", array(&lua, objects))?;
                data.raw_set("common_prefixes", array(&lua, prefixes))?;

                respond(&lua, true, Value::Table(data), target).await
            },
        );
    }
}

fn object_to_table(lua: &Lua, object: Object) -> LuaResult<Table> {
    let t = lua.create_table()?;
    set_opt(&t, "key", object.key)?;
    set_opt(&t, "size", object.size)?;
    set_opt(&t, "etag", object.e_tag)?;
    set_opt(
        &t,
        "storage_class",
        object.storage_class.map(|v| v.as_str().to_string()),
    )?;
    set_opt(
        &t,
        "last_modified",
        object.last_modified.as_ref().and_then(date_to_string),
    )?;
    Ok(t)
}

#[derive(Clone)]
struct ListObjectVersionsState {
    bucket: String,
    prefix: Option<String>,
    delimiter: Option<String>,
    key_marker: Option<String>,
    version_id_marker: Option<String>,
    max_keys: Option<i32>,
}

struct ListObjectVersions {
    client: Client,
    state: Arc<Mutex<ListObjectVersionsState>>,
}

stateful!(ListObjectVersions, ListObjectVersionsState);

impl UserData for ListObjectVersions {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "list_object_versions");
        methods.add_function("prefix", |_, (ud, v): (AnyUserData, String)| {
            Self::update(ud, |s| s.prefix = Some(v))
        });

        methods.add_function("delimiter", |_, (ud, v): (AnyUserData, String)| {
            Self::update(ud, |s| s.delimiter = Some(v))
        });

        methods.add_function(
            "start_after",
            |_, (ud, key, version_id): (AnyUserData, String, Option<String>)| {
                {
                    let this = ud.borrow::<Self>()?;
                    let mut state = this.state.lock().unwrap();
                    state.key_marker = Some(key);
                    state.version_id_marker = version_id;
                }
                Ok(ud)
            },
        );

        methods.add_function("max_keys", |_, (ud, v): (AnyUserData, i32)| {
            check_max_keys(&v)?;
            Self::update(ud, |s| s.max_keys = Some(v))
        });

        methods.add_async_function(
            "send",
            |lua, (ud, target): (AnyUserData, Value)| async move {
                let target = target_from_value(&target)?;
                let (client, state) = {
                    let this = ud.borrow::<Self>()?;
                    (this.client.clone(), this.state.lock().unwrap().clone())
                };

                let versions = lua.create_table()?;
                let delete_markers = lua.create_table()?;
                let prefixes = lua.create_table()?;
                let mut n_versions = 0;
                let mut n_markers = 0;
                let mut n_prefixes = 0;

                let mut key_marker = state.key_marker.clone();
                let mut version_id_marker = state.version_id_marker.clone();
                'pages: loop {
                    let mut req = client.list_object_versions().bucket(&state.bucket);
                    if let Some(v) = &state.prefix {
                        req = req.prefix(v);
                    }
                    if let Some(v) = &state.delimiter {
                        req = req.delimiter(v);
                    }
                    if let Some(v) = &key_marker {
                        req = req.key_marker(v);
                    }
                    if let Some(v) = &version_id_marker {
                        req = req.version_id_marker(v);
                    }
                    if let Some(n) = state.max_keys {
                        req = req.max_keys(n.min(1000));
                    }

                    let page = req
                        .send()
                        .await
                        .map_err(|e| sdk_err("list_object_versions", e))?;

                    let mut entries: Vec<(String, Result<ObjectVersion, DeleteMarkerEntry>)> =
                        Vec::new();
                    for v in page.versions.unwrap_or_default() {
                        entries.push((v.key.clone().unwrap_or_default(), Ok(v)));
                    }
                    for m in page.delete_markers.unwrap_or_default() {
                        entries.push((m.key.clone().unwrap_or_default(), Err(m)));
                    }
                    entries.sort_by(|a, b| a.0.cmp(&b.0));
                    for (_, entry) in entries {
                        if state
                            .max_keys
                            .is_some_and(|max| n_versions + n_markers >= max)
                        {
                            break;
                        }
                        match entry {
                            Ok(version) => {
                                n_versions += 1;
                                versions.raw_set(n_versions, version_to_table(&lua, version)?)?;
                            }
                            Err(marker) => {
                                n_markers += 1;
                                delete_markers
                                    .raw_set(n_markers, delete_marker_to_table(&lua, marker)?)?;
                            }
                        }
                    }

                    for cp in page.common_prefixes.unwrap_or_default() {
                        if let Some(p) = cp.prefix {
                            n_prefixes += 1;
                            prefixes.raw_set(n_prefixes, p)?;
                        }
                    }
                    if state
                        .max_keys
                        .is_some_and(|max| n_versions + n_markers >= max)
                    {
                        break 'pages;
                    }

                    if page.is_truncated != Some(true) {
                        break;
                    }

                    if page.next_key_marker.is_none() && page.next_version_id_marker.is_none() {
                        break;
                    }
                    key_marker = page.next_key_marker;
                    version_id_marker = page.next_version_id_marker;
                }

                let data = lua.create_table()?;
                data.raw_set("versions", array(&lua, versions))?;
                data.raw_set("delete_markers", array(&lua, delete_markers))?;
                data.raw_set("common_prefixes", array(&lua, prefixes))?;

                respond(&lua, true, Value::Table(data), target).await
            },
        );
    }
}

fn version_to_table(lua: &Lua, version: ObjectVersion) -> LuaResult<Table> {
    let t = lua.create_table()?;
    set_opt(&t, "key", version.key)?;
    set_opt(&t, "version_id", version.version_id)?;

    t.raw_set("is_latest", version.is_latest.unwrap_or(false))?;
    set_opt(&t, "size", version.size)?;
    set_opt(&t, "etag", version.e_tag)?;
    set_opt(
        &t,
        "storage_class",
        version.storage_class.map(|v| v.as_str().to_string()),
    )?;
    set_opt(
        &t,
        "last_modified",
        version.last_modified.as_ref().and_then(date_to_string),
    )?;
    Ok(t)
}

fn delete_marker_to_table(lua: &Lua, marker: DeleteMarkerEntry) -> LuaResult<Table> {
    let t = lua.create_table()?;
    set_opt(&t, "key", marker.key)?;
    set_opt(&t, "version_id", marker.version_id)?;
    t.raw_set("is_latest", marker.is_latest.unwrap_or(false))?;
    set_opt(
        &t,
        "last_modified",
        marker.last_modified.as_ref().and_then(date_to_string),
    )?;
    Ok(t)
}

struct HeadObject {
    client: Client,
    bucket: String,
    key: String,
    version_id: Arc<Mutex<Option<String>>>,
}

impl UserData for HeadObject {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "head_object");
        methods.add_function("version_id", |_, (ud, v): (AnyUserData, String)| {
            *ud.borrow::<Self>()?.version_id.lock().unwrap() = Some(v);
            Ok(ud)
        });

        methods.add_async_function(
            "send",
            |lua, (ud, target): (AnyUserData, Value)| async move {
                let target = target_from_value(&target)?;
                let (client, bucket, key, version_id) = {
                    let this = ud.borrow::<Self>()?;
                    (
                        this.client.clone(),
                        this.bucket.clone(),
                        this.key.clone(),
                        this.version_id.lock().unwrap().clone(),
                    )
                };

                let mut req = client.head_object().bucket(bucket.clone()).key(key);
                if let Some(v) = version_id {
                    req = req.version_id(v);
                }

                let out = match req.send().await {
                    Ok(out) => out,

                    Err(SdkError::ServiceError(e))
                        if matches!(e.err(), HeadObjectError::NotFound(_)) =>
                    {
                        if let Err(SdkError::ServiceError(b)) =
                            client.head_bucket().bucket(&bucket).send().await
                            && matches!(b.err(), HeadBucketError::NotFound(_))
                        {
                            return Err(err_in(
                                "head_object",
                                format!("bucket '{bucket}' does not exist"),
                            ));
                        }
                        return respond(&lua, false, Value::Nil, target).await;
                    }
                    Err(e) => return Err(sdk_err("head_object", e)),
                };

                let t = lua.create_table()?;
                set_opt(&t, "content_length", out.content_length)?;
                set_opt(&t, "content_type", out.content_type)?;
                set_opt(&t, "etag", out.e_tag)?;
                set_opt(&t, "version_id", out.version_id)?;
                set_opt(
                    &t,
                    "storage_class",
                    out.storage_class.map(|v| v.as_str().to_string()),
                )?;
                set_opt(
                    &t,
                    "last_modified",
                    out.last_modified.as_ref().and_then(date_to_string),
                )?;

                let metadata = lua.create_table()?;
                for (k, v) in out.metadata.unwrap_or_default() {
                    metadata.raw_set(k, v)?;
                }
                t.raw_set("metadata", metadata)?;

                respond(&lua, true, Value::Table(t), target).await
            },
        );
    }
}

struct GetObject {
    client: Client,
    bucket: String,
    key: String,
    version_id: Arc<Mutex<Option<String>>>,
    range: Arc<Mutex<Option<String>>>,
    parse: Arc<Mutex<Option<String>>>,
}

impl UserData for GetObject {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "get_object");
        methods.add_function("version_id", |_, (ud, v): (AnyUserData, String)| {
            *ud.borrow::<Self>()?.version_id.lock().unwrap() = Some(v);
            Ok(ud)
        });

        methods.add_function("range", |_, (ud, v): (AnyUserData, String)| {
            *ud.borrow::<Self>()?.range.lock().unwrap() = Some(v);
            Ok(ud)
        });

        methods.add_function("parse", |_, (ud, fmt): (AnyUserData, String)| {
            parse_format(&fmt)?;
            *ud.borrow::<Self>()?.parse.lock().unwrap() = Some(fmt);
            Ok(ud)
        });

        methods.add_async_function(
            "send",
            |lua, (ud, target): (AnyUserData, Value)| async move {
                let target = target_from_value(&target)?;
                let (client, bucket, key, version_id, range, parse) = {
                    let this = ud.borrow::<Self>()?;
                    (
                        this.client.clone(),
                        this.bucket.clone(),
                        this.key.clone(),
                        this.version_id.lock().unwrap().clone(),
                        this.range.lock().unwrap().clone(),
                        this.parse.lock().unwrap().clone(),
                    )
                };

                let mut req = client.get_object().bucket(bucket).key(key);
                if let Some(v) = version_id {
                    req = req.version_id(v);
                }
                if let Some(v) = range {
                    req = req.range(v);
                }

                let out = match req.send().await {
                    Ok(out) => out,

                    Err(SdkError::ServiceError(e))
                        if matches!(e.err(), GetObjectError::NoSuchKey(_)) =>
                    {
                        let env = envelope(&lua, false)?;
                        return Ok(MultiValue::from_vec(vec![Value::Table(env), Value::Nil]));
                    }
                    Err(e) => return Err(sdk_err("get_object", e)),
                };

                let env = envelope(&lua, true)?;
                if let Some(v) = &out.content_type {
                    env.raw_set("content_type", v.clone())?;
                }
                set_opt(&env, "content_length", out.content_length)?;
                if let Some(v) = &out.e_tag {
                    env.raw_set("etag", v.clone())?;
                }
                if let Some(v) = &out.version_id {
                    env.raw_set("version_id", v.clone())?;
                }
                set_opt(
                    &env,
                    "last_modified",
                    out.last_modified.as_ref().and_then(date_to_string),
                )?;

                let mut body = out.body;

                let second = match target {
                    None => {
                        let bytes = body
                            .collect()
                            .await
                            .map_err(|e| sdk_err("get_object", e))?
                            .into_bytes();
                        parse_body(&lua, parse.as_deref(), &bytes)?
                    }
                    Some(Redirect::Capture { kind, .. }) => {
                        let bytes = body
                            .collect()
                            .await
                            .map_err(|e| sdk_err("get_object", e))?
                            .into_bytes();
                        capture_to_value(&lua, kind, &bytes)?
                    }
                    Some(Redirect::Null) => {
                        while let Some(chunk) = body.next().await {
                            chunk.map_err(|e| sdk_err("get_object", e))?;
                        }
                        Value::Nil
                    }

                    Some(Redirect::File { path, file, append }) => {
                        let mut handle = Some(open_shared_file(&path, &file, append)?);
                        while let Some(chunk) = body.next().await {
                            let chunk = chunk.map_err(|e| sdk_err("get_object", e))?;
                            let f = handle.take().expect("handle round-trips each chunk");
                            handle = Some(write_all_blocking(f, chunk.to_vec(), &path).await?);
                        }
                        Value::String(lua.create_string(path.to_string_lossy().as_bytes())?)
                    }
                    Some(Redirect::Inherit(_) | Redirect::AliasStdout | Redirect::AliasStderr) => {
                        unreachable!("rejected by target_from_value")
                    }
                };

                Ok(MultiValue::from_vec(vec![Value::Table(env), second]))
            },
        );
    }
}

fn parse_format(fmt: &str) -> LuaResult<&str> {
    match fmt {
        "json" | "yaml" | "toml" => Ok(fmt),
        other => Err(err_in(
            "aws.s3:parse",
            format!("unknown format '{other}', expected \"json\", \"yaml\" or \"toml\""),
        )),
    }
}

fn parse_body(lua: &Lua, format: Option<&str>, bytes: &[u8]) -> LuaResult<Value> {
    let Some(format) = format else {
        return Ok(Value::String(lua.create_string(bytes)?));
    };
    let format = parse_format(format)?;
    let fail = |e: String| {
        err_in(
            "get_object:parse",
            format!("body is not valid {format}: {e}"),
        )
    };
    let text = std::str::from_utf8(bytes).map_err(|e| fail(e.to_string()))?;

    let to_lua = |v: &crate::scripting::value::Value| {
        crate::scripting::codec::to_lua(lua, v).map_err(|e| {
            let m = e.to_string();
            let m = m.strip_prefix("runtime error: ").unwrap_or(&m);
            fail(m.replace(&format!(" {}", crate::scripting::bignum::HINT), ""))
        })
    };
    match format {
        "json" => {
            use crate::scripting::json::{decode_options, parse_options, value::from_json};
            let o = crate::scripting::opts::Opts::default();
            let at = |m: &str, (line, col): (u32, u32)| {
                fail(format!("{m} at line {line}, column {}", col + 1))
            };
            let tree = jsonito::parse_with(text, &parse_options(&o))
                .map_err(|e| at(&e.message, e.line_col(text)))?;
            let v = jsonito::Value::from_tree_with(&tree, &decode_options(&o))
                .map_err(|e| at(&e.message, e.line_col(text)))?;
            to_lua(&from_json(&v))
        }

        "yaml" => to_lua(&crate::scripting::yaml::value::parse_text(text).map_err(fail)?),
        _ => {
            let t = tomlito::Value::parse(text).map_err(|e| fail(e.to_string()))?;

            let v = crate::scripting::toml::value::from_toml(&t);
            crate::scripting::codec::to_lua(lua, &v)
        }
    }
}

fn tag_set_to_table(lua: &Lua, tags: &[Tag]) -> LuaResult<Table> {
    let t = lua.create_table()?;
    for tag in tags {
        t.raw_set(tag.key(), tag.value())?;
    }
    Ok(t)
}

fn table_to_tagging(tags: &Table) -> LuaResult<Tagging> {
    let mut pairs: BTreeMap<String, String> = BTreeMap::new();
    for entry in tags.pairs::<Value, Value>() {
        let (k, v) = entry?;
        let (Value::String(k), Value::String(v)) = (&k, &v) else {
            return Err(mlua::Error::runtime(format!(
                "tags must be a table of string keys to string values, got {} = {}",
                k.type_name(),
                v.type_name()
            )));
        };
        pairs.insert(k.to_str()?.to_owned(), v.to_str()?.to_owned());
    }

    let mut set = Vec::with_capacity(pairs.len());
    for (k, v) in pairs {
        set.push(
            Tag::builder()
                .key(k)
                .value(v)
                .build()
                .map_err(|e| mlua::Error::runtime(format!("invalid tag: {e}")))?,
        );
    }
    Tagging::builder()
        .set_tag_set(Some(set))
        .build()
        .map_err(|e| mlua::Error::runtime(format!("invalid tag set: {e}")))
}

fn is_no_such_tag_set(err: &impl ProvideErrorMetadata) -> bool {
    err.code() == Some("NoSuchTagSet")
}

fn require_non_empty(what: &str, value: &str) -> LuaResult<()> {
    if value.is_empty() {
        return Err(mlua::Error::runtime(format!("{what} must not be empty")));
    }
    Ok(())
}

fn no_target(extra: &Value) -> LuaResult<()> {
    if extra.is_nil() {
        return Ok(());
    }
    Err(err_in(
        "aws.s3",
        "tagging operations take no :send() target (there is no body to redirect)",
    ))
}

fn tagging_result(env: Table, data: Value) -> LuaResult<MultiValue> {
    Ok(MultiValue::from_vec(vec![Value::Table(env), data]))
}

struct GetObjectTagging {
    client: Client,
    bucket: String,
    key: String,
    version_id: Arc<Mutex<Option<String>>>,
}

impl UserData for GetObjectTagging {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "get_object_tagging");
        methods.add_function("version_id", |_, (ud, v): (AnyUserData, String)| {
            *ud.borrow::<Self>()?.version_id.lock().unwrap() = Some(v);
            Ok(ud)
        });

        methods.add_async_function(
            "send",
            |lua, (ud, extra): (AnyUserData, Value)| async move {
                no_target(&extra)?;
                let (client, bucket, key, version_id) = {
                    let this = ud.borrow::<Self>()?;
                    (
                        this.client.clone(),
                        this.bucket.clone(),
                        this.key.clone(),
                        this.version_id.lock().unwrap().clone(),
                    )
                };

                let mut req = client.get_object_tagging().bucket(bucket).key(key);
                if let Some(v) = version_id {
                    req = req.version_id(v);
                }

                let out = match req.send().await {
                    Ok(out) => out,
                    Err(SdkError::ServiceError(e)) if e.err().code() == Some("NoSuchKey") => {
                        return tagging_result(envelope(&lua, false)?, Value::Nil);
                    }
                    Err(e) => return Err(sdk_err("get_object_tagging", e)),
                };

                let env = envelope(&lua, true)?;
                if let Some(v) = &out.version_id {
                    env.raw_set("version_id", v.clone())?;
                }
                let tags = tag_set_to_table(&lua, out.tag_set())?;
                tagging_result(env, Value::Table(tags))
            },
        );
    }
}

struct PutObjectTagging {
    client: Client,
    bucket: String,
    key: String,
    version_id: Arc<Mutex<Option<String>>>,
    tags: Arc<Mutex<Option<Tagging>>>,
}

impl UserData for PutObjectTagging {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "put_object_tagging");
        methods.add_function("version_id", |_, (ud, v): (AnyUserData, String)| {
            *ud.borrow::<Self>()?.version_id.lock().unwrap() = Some(v);
            Ok(ud)
        });

        methods.add_function("tags", |_, (ud, tags): (AnyUserData, Table)| {
            let tagging = table_to_tagging(&tags)?;
            *ud.borrow::<Self>()?.tags.lock().unwrap() = Some(tagging);
            Ok(ud)
        });

        methods.add_async_function(
            "send",
            |lua, (ud, extra): (AnyUserData, Value)| async move {
                no_target(&extra)?;
                let (client, bucket, key, version_id, tags) = {
                    let this = ud.borrow::<Self>()?;
                    (
                        this.client.clone(),
                        this.bucket.clone(),
                        this.key.clone(),
                        this.version_id.lock().unwrap().clone(),
                        this.tags.lock().unwrap().clone(),
                    )
                };

                let Some(tags) = tags else {
                    return Err(mlua::Error::runtime(
                        "put_object_tagging requires :tags(t) — a put replaces the \
                     entire tag set; use delete_object_tagging to clear it",
                    ));
                };

                let mut req = client
                    .put_object_tagging()
                    .bucket(bucket)
                    .key(key)
                    .tagging(tags);
                if let Some(v) = version_id {
                    req = req.version_id(v);
                }

                let out = req
                    .send()
                    .await
                    .map_err(|e| sdk_err("put_object_tagging", e))?;

                let env = envelope(&lua, true)?;

                if let Some(v) = &out.version_id {
                    env.raw_set("version_id", v.clone())?;
                }
                tagging_result(env, Value::Nil)
            },
        );
    }
}

struct DeleteObjectTagging {
    client: Client,
    bucket: String,
    key: String,
    version_id: Arc<Mutex<Option<String>>>,
}

impl UserData for DeleteObjectTagging {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "delete_object_tagging");
        methods.add_function("version_id", |_, (ud, v): (AnyUserData, String)| {
            *ud.borrow::<Self>()?.version_id.lock().unwrap() = Some(v);
            Ok(ud)
        });

        methods.add_async_function(
            "send",
            |lua, (ud, extra): (AnyUserData, Value)| async move {
                no_target(&extra)?;
                let (client, bucket, key, version_id) = {
                    let this = ud.borrow::<Self>()?;
                    (
                        this.client.clone(),
                        this.bucket.clone(),
                        this.key.clone(),
                        this.version_id.lock().unwrap().clone(),
                    )
                };

                let mut req = client.delete_object_tagging().bucket(bucket).key(key);
                if let Some(v) = version_id {
                    req = req.version_id(v);
                }

                let out = req
                    .send()
                    .await
                    .map_err(|e| sdk_err("delete_object_tagging", e))?;

                let env = envelope(&lua, true)?;
                if let Some(v) = &out.version_id {
                    env.raw_set("version_id", v.clone())?;
                }
                tagging_result(env, Value::Nil)
            },
        );
    }
}

struct GetBucketTagging {
    client: Client,
    bucket: String,
}

impl UserData for GetBucketTagging {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "get_bucket_tagging");
        methods.add_async_function(
            "send",
            |lua, (ud, extra): (AnyUserData, Value)| async move {
                no_target(&extra)?;
                let (client, bucket) = {
                    let this = ud.borrow::<Self>()?;
                    (this.client.clone(), this.bucket.clone())
                };

                let tags = match client.get_bucket_tagging().bucket(bucket).send().await {
                    Ok(out) => tag_set_to_table(&lua, out.tag_set())?,

                    Err(SdkError::ServiceError(e)) if is_no_such_tag_set(e.err()) => {
                        lua.create_table()?
                    }
                    Err(e) => return Err(sdk_err("get_bucket_tagging", e)),
                };

                let env = envelope(&lua, true)?;
                tagging_result(env, Value::Table(tags))
            },
        );
    }
}

struct PutBucketTagging {
    client: Client,
    bucket: String,
    tags: Arc<Mutex<Option<Tagging>>>,
}

impl UserData for PutBucketTagging {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "put_bucket_tagging");
        methods.add_function("tags", |_, (ud, tags): (AnyUserData, Table)| {
            let tagging = table_to_tagging(&tags)?;
            *ud.borrow::<Self>()?.tags.lock().unwrap() = Some(tagging);
            Ok(ud)
        });

        methods.add_async_function(
            "send",
            |lua, (ud, extra): (AnyUserData, Value)| async move {
                no_target(&extra)?;
                let (client, bucket, tags) = {
                    let this = ud.borrow::<Self>()?;
                    (
                        this.client.clone(),
                        this.bucket.clone(),
                        this.tags.lock().unwrap().clone(),
                    )
                };

                let Some(tags) = tags else {
                    return Err(mlua::Error::runtime(
                        "put_bucket_tagging requires :tags(t) — a put replaces the \
                     entire tag set; use delete_bucket_tagging to clear it",
                    ));
                };

                client
                    .put_bucket_tagging()
                    .bucket(bucket)
                    .tagging(tags)
                    .send()
                    .await
                    .map_err(|e| sdk_err("put_bucket_tagging", e))?;

                let env = envelope(&lua, true)?;
                tagging_result(env, Value::Nil)
            },
        );
    }
}

struct DeleteBucketTagging {
    client: Client,
    bucket: String,
}

impl UserData for DeleteBucketTagging {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "delete_bucket_tagging");
        methods.add_async_function(
            "send",
            |lua, (ud, extra): (AnyUserData, Value)| async move {
                no_target(&extra)?;
                let (client, bucket) = {
                    let this = ud.borrow::<Self>()?;
                    (this.client.clone(), this.bucket.clone())
                };

                client
                    .delete_bucket_tagging()
                    .bucket(bucket)
                    .send()
                    .await
                    .map_err(|e| sdk_err("delete_bucket_tagging", e))?;

                let env = envelope(&lua, true)?;
                tagging_result(env, Value::Nil)
            },
        );
    }
}

pub(crate) fn module(lua: &Lua, source: ClientSource) -> LuaResult<Table> {
    let exports = lua.create_table()?;

    let c = source.clone();
    exports.raw_set(
        "list_buckets",
        lua.async_function("aws.s3.list_buckets", move |_, ()| {
            let c = c.clone();
            async move {
                Ok(ListBuckets {
                    client: c.s3().await,
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "list_objects",
        lua.async_function("aws.s3.list_objects", move |_, bucket: String| {
            let c = c.clone();
            async move {
                require_non_empty("bucket", &bucket)?;
                Ok(ListObjects {
                    client: c.s3().await,
                    state: Arc::new(Mutex::new(ListObjectsState {
                        bucket,
                        prefix: None,
                        delimiter: None,
                        start_after: None,
                        max_keys: None,
                    })),
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "list_object_versions",
        lua.async_function("aws.s3.list_object_versions", move |_, bucket: String| {
            let c = c.clone();
            async move {
                require_non_empty("bucket", &bucket)?;
                Ok(ListObjectVersions {
                    client: c.s3().await,
                    state: Arc::new(Mutex::new(ListObjectVersionsState {
                        bucket,
                        prefix: None,
                        delimiter: None,
                        key_marker: None,
                        version_id_marker: None,
                        max_keys: None,
                    })),
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "head_object",
        lua.async_function(
            "aws.s3.head_object",
            move |_, (bucket, key): (String, String)| {
                let c = c.clone();
                async move {
                    require_non_empty("bucket", &bucket)?;
                    require_non_empty("key", &key)?;
                    Ok(HeadObject {
                        client: c.s3().await,
                        bucket,
                        key,
                        version_id: Arc::new(Mutex::new(None)),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "get_object",
        lua.async_function(
            "aws.s3.get_object",
            move |_, (bucket, key): (String, String)| {
                let c = c.clone();
                async move {
                    require_non_empty("bucket", &bucket)?;
                    require_non_empty("key", &key)?;
                    Ok(GetObject {
                        client: c.s3().await,
                        bucket,
                        key,
                        version_id: Arc::new(Mutex::new(None)),
                        range: Arc::new(Mutex::new(None)),
                        parse: Arc::new(Mutex::new(None)),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "get_object_tagging",
        lua.async_function(
            "aws.s3.get_object_tagging",
            move |_, (bucket, key): (String, String)| {
                let c = c.clone();
                async move {
                    require_non_empty("bucket", &bucket)?;
                    require_non_empty("key", &key)?;
                    Ok(GetObjectTagging {
                        client: c.s3().await,
                        bucket,
                        key,
                        version_id: Arc::new(Mutex::new(None)),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "put_object_tagging",
        lua.async_function(
            "aws.s3.put_object_tagging",
            move |_, (bucket, key): (String, String)| {
                let c = c.clone();
                async move {
                    require_non_empty("bucket", &bucket)?;
                    require_non_empty("key", &key)?;
                    Ok(PutObjectTagging {
                        client: c.s3().await,
                        bucket,
                        key,
                        version_id: Arc::new(Mutex::new(None)),
                        tags: Arc::new(Mutex::new(None)),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "delete_object_tagging",
        lua.async_function(
            "aws.s3.delete_object_tagging",
            move |_, (bucket, key): (String, String)| {
                let c = c.clone();
                async move {
                    require_non_empty("bucket", &bucket)?;
                    require_non_empty("key", &key)?;
                    Ok(DeleteObjectTagging {
                        client: c.s3().await,
                        bucket,
                        key,
                        version_id: Arc::new(Mutex::new(None)),
                    })
                }
            },
        )?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "get_bucket_tagging",
        lua.async_function("aws.s3.get_bucket_tagging", move |_, bucket: String| {
            let c = c.clone();
            async move {
                require_non_empty("bucket", &bucket)?;
                Ok(GetBucketTagging {
                    client: c.s3().await,
                    bucket,
                })
            }
        })?,
    )?;

    let c = source.clone();
    exports.raw_set(
        "put_bucket_tagging",
        lua.async_function("aws.s3.put_bucket_tagging", move |_, bucket: String| {
            let c = c.clone();
            async move {
                require_non_empty("bucket", &bucket)?;
                Ok(PutBucketTagging {
                    client: c.s3().await,
                    bucket,
                    tags: Arc::new(Mutex::new(None)),
                })
            }
        })?,
    )?;

    exports.raw_set(
        "delete_bucket_tagging",
        lua.async_function("aws.s3.delete_bucket_tagging", move |_, bucket: String| {
            let c = source.clone();
            async move {
                require_non_empty("bucket", &bucket)?;
                Ok(DeleteBucketTagging {
                    client: c.s3().await,
                    bucket,
                })
            }
        })?,
    )?;

    Ok(exports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripting::redirect::InheritTarget;
    use aws_sdk_s3::types::{ObjectStorageClass, ObjectVersionStorageClass};

    #[test]
    fn converts_object_fields() {
        let lua = Lua::new();
        let object = Object::builder()
            .key("logs/a.txt")
            .size(1234)
            .e_tag("\"abc\"")
            .storage_class(ObjectStorageClass::Standard)
            .last_modified(aws_smithy_types::DateTime::from_secs(1_700_000_000))
            .build();

        let t = object_to_table(&lua, object).unwrap();

        assert_eq!(t.get::<String>("key").unwrap(), "logs/a.txt");
        assert_eq!(t.get::<i64>("size").unwrap(), 1234);
        assert_eq!(t.get::<String>("etag").unwrap(), "\"abc\"");
        assert_eq!(t.get::<String>("storage_class").unwrap(), "STANDARD");
        assert_eq!(
            t.get::<String>("last_modified").unwrap(),
            "2023-11-14T22:13:20Z"
        );
    }

    #[test]
    fn absent_object_fields_are_omitted() {
        let lua = Lua::new();
        let t = object_to_table(&lua, Object::builder().key("k").build()).unwrap();

        assert_eq!(t.get::<String>("key").unwrap(), "k");
        assert!(t.get::<Value>("size").unwrap().is_nil());
        assert!(t.get::<Value>("etag").unwrap().is_nil());
    }

    #[test]
    fn converts_version_fields() {
        let lua = Lua::new();
        let version = ObjectVersion::builder()
            .key("conf.json")
            .version_id("3sL4kqtJlcpXroDTDmJ+rmSpXd3dIbrHY+MTRCxf3vjVBH40Nr8X8gdRQBpUMLUo")
            .is_latest(true)
            .size(42)
            .e_tag("\"abc\"")
            .storage_class(ObjectVersionStorageClass::Standard)
            .last_modified(aws_smithy_types::DateTime::from_secs(1_700_000_000))
            .build();

        let t = version_to_table(&lua, version).unwrap();

        assert_eq!(t.get::<String>("key").unwrap(), "conf.json");
        assert_eq!(
            t.get::<String>("version_id").unwrap(),
            "3sL4kqtJlcpXroDTDmJ+rmSpXd3dIbrHY+MTRCxf3vjVBH40Nr8X8gdRQBpUMLUo"
        );
        assert!(t.get::<bool>("is_latest").unwrap());
        assert_eq!(t.get::<i64>("size").unwrap(), 42);
        assert_eq!(t.get::<String>("etag").unwrap(), "\"abc\"");
        assert_eq!(t.get::<String>("storage_class").unwrap(), "STANDARD");
        assert_eq!(
            t.get::<String>("last_modified").unwrap(),
            "2023-11-14T22:13:20Z"
        );
    }

    #[test]
    fn absent_is_latest_reads_as_false() {
        let lua = Lua::new();
        let t = version_to_table(&lua, ObjectVersion::builder().key("k").build()).unwrap();
        assert!(!t.get::<bool>("is_latest").unwrap());

        let t =
            delete_marker_to_table(&lua, DeleteMarkerEntry::builder().key("k").build()).unwrap();
        assert!(!t.get::<bool>("is_latest").unwrap());
    }

    #[test]
    fn converts_delete_marker_fields() {
        let lua = Lua::new();
        let marker = DeleteMarkerEntry::builder()
            .key("gone.txt")
            .version_id("v9")
            .is_latest(true)
            .last_modified(aws_smithy_types::DateTime::from_secs(1_700_000_000))
            .build();

        let t = delete_marker_to_table(&lua, marker).unwrap();

        assert_eq!(t.get::<String>("key").unwrap(), "gone.txt");
        assert_eq!(t.get::<String>("version_id").unwrap(), "v9");
        assert!(t.get::<bool>("is_latest").unwrap());
        assert_eq!(
            t.get::<String>("last_modified").unwrap(),
            "2023-11-14T22:13:20Z"
        );
        assert!(t.get::<Value>("size").unwrap().is_nil());
        assert!(t.get::<Value>("etag").unwrap().is_nil());
        assert!(t.get::<Value>("storage_class").unwrap().is_nil());
    }

    #[test]
    fn converts_bucket_fields() {
        let lua = Lua::new();
        let bucket = Bucket::builder()
            .name("my-bucket")
            .bucket_region("eu-central-1")
            .creation_date(aws_smithy_types::DateTime::from_secs(1_600_000_000))
            .build();

        let t = bucket_to_table(&lua, bucket).unwrap();

        assert_eq!(t.get::<String>("name").unwrap(), "my-bucket");
        assert_eq!(t.get::<String>("region").unwrap(), "eu-central-1");
        assert_eq!(
            t.get::<String>("creation_date").unwrap(),
            "2020-09-13T12:26:40Z"
        );
    }

    #[test]
    fn parses_json_body_on_request() {
        let lua = Lua::new();
        let v = parse_body(&lua, Some("json"), br#"{"a":1}"#).unwrap();
        let t = match v {
            Value::Table(t) => t,
            other => panic!("expected a table, got {}", other.type_name()),
        };
        assert_eq!(t.get::<i64>("a").unwrap(), 1);
    }

    #[test]
    fn malformed_json_raises_when_parse_requested() {
        let lua = Lua::new();
        let err = parse_body(&lua, Some("json"), b"not json at all").unwrap_err();
        assert!(err.to_string().contains("get_object:parse"), "{err}");
    }

    #[test]
    fn parses_json_body_like_json_parse() {
        use mlua::LuaSerdeExt;
        let lua = Lua::new();
        let v = parse_body(&lua, Some("json"), br#"{"a":null,"b":[1.5]}"#).unwrap();
        let Value::Table(t) = v else {
            panic!("expected a table");
        };
        assert_eq!(t.get::<Value>("a").unwrap(), lua.null());

        let err = parse_body(&lua, Some("json"), br#"{"n":18446744073709551616}"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("body is not valid json: "), "{err}");
        assert!(err.contains("beyond 2^53"), "{err}");
        assert!(
            !err.contains("big_numbers") && !err.contains("option"),
            "{err}"
        );
        let err = parse_body(&lua, Some("json"), br#"{"a":1,"a":2}"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("body is not valid json: "), "{err}");
        let err = parse_body(&lua, Some("json"), b"[1,")
            .unwrap_err()
            .to_string();
        assert!(err.contains("at line 1, column"), "{err}");
    }

    #[test]
    fn parses_yaml_body_strictly() {
        let lua = Lua::new();
        let v = parse_body(&lua, Some("yaml"), b"a: 1\n2: [x]\n").unwrap();
        let Value::Table(t) = v else {
            panic!("expected a table");
        };
        assert_eq!(t.get::<i64>("a").unwrap(), 1);
        assert_eq!(t.get::<Vec<String>>("2").unwrap(), ["x"]);

        let err = parse_body(&lua, Some("yaml"), b"a: 1\na: 2\n")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("body is not valid yaml: key \"a\" occurs twice"),
            "{err}"
        );
        assert!(!err.contains("option"), "{err}");
        let err = parse_body(&lua, Some("yaml"), b"n: 18446744073709551616\n")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("integer 18446744073709551616 at `n` is beyond 2^53"),
            "{err}"
        );
        assert!(
            !err.contains("BigNumbers") && !err.contains("big_numbers") && !err.contains("option"),
            "{err}"
        );

        let v = parse_body(&lua, Some("yaml"), b"a: &x [1]\nb: *x\n").unwrap();
        let Value::Table(t) = v else {
            panic!("expected a table");
        };
        assert_eq!(t.get::<Vec<i64>>("b").unwrap(), [1]);
        let err = parse_body(&lua, Some("yaml"), b"a: &x {k: 1}\nb: {<<: *x}\n")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("body is not valid yaml: merge key `<<` is not applied at byte 17"),
            "{err}"
        );
        assert!(
            !err.contains("MergeKeys") && !err.contains("option"),
            "{err}"
        );
        let err = parse_body(&lua, Some("yaml"), b"a: [")
            .unwrap_err()
            .to_string();
        assert!(err.contains("body is not valid yaml: "), "{err}");
    }

    #[test]
    fn unknown_parse_format_raises() {
        let lua = Lua::new();
        assert!(parse_format("xml").is_err());
        assert!(parse_body(&lua, Some("xml"), b"<a/>").is_err());
    }

    #[test]
    fn body_is_a_string_by_default() {
        let lua = Lua::new();
        let v = parse_body(&lua, None, br#"{"a":1}"#).unwrap();
        assert!(matches!(v, Value::String(_)));
    }

    #[test]
    fn max_keys_must_be_positive() {
        assert!(check_max_keys(&0).is_err());
        assert!(check_max_keys(&-3).is_err());
        assert!(check_max_keys(&1).is_ok());
    }

    #[test]
    fn binary_body_survives_intact() {
        let lua = Lua::new();
        let bytes = [0u8, 159, 146, 150];
        let v = parse_body(&lua, None, &bytes).unwrap();
        match v {
            Value::String(s) => assert_eq!(s.as_bytes().to_vec(), bytes),
            other => panic!("expected a string, got {}", other.type_name()),
        }
    }

    #[test]
    fn rejects_non_redirect_target() {
        let msg = match target_from_value(&Value::Integer(1)) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("an integer is not a target"),
        };
        assert!(msg.contains("expected a body target"), "{msg}");
        assert!(msg.contains("proc.file(path)"), "{msg}");
    }

    #[test]
    fn nil_target_is_none() {
        assert!(target_from_value(&Value::Nil).unwrap().is_none());
    }

    #[test]
    fn rejects_inherit_and_stream_aliases() {
        let lua = Lua::new();

        for sentinel in [
            Redirect::Inherit(InheritTarget::Same),
            Redirect::Inherit(InheritTarget::Stdout),
            Redirect::Inherit(InheritTarget::Stderr),
            Redirect::AliasStdout,
            Redirect::AliasStderr,
        ] {
            let ud = lua.create_userdata(sentinel).unwrap();
            match target_from_value(&Value::UserData(ud)) {
                Err(e) => assert!(e.to_string().contains("expected a body target")),
                Ok(_) => panic!("this sentinel is not a body target"),
            }
        }
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, f)
    }

    #[test]
    fn capture_target_returns_the_bytes() {
        let lua = Lua::new();
        let target = Redirect::Capture {
            kind: crate::scripting::redirect::CaptureKind::String,
            id: 0,
        };
        let v = block_on(deliver_bytes(&lua, &target, b"payload")).unwrap();
        match v {
            Value::String(s) => assert_eq!(s.to_str().unwrap().to_owned(), "payload"),
            other => panic!("expected a string, got {}", other.type_name()),
        }
    }

    #[test]
    fn file_target_writes_and_returns_the_path() {
        let lua = Lua::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.json");
        let target = Redirect::File {
            path: path.clone(),
            file: Arc::new(Mutex::new(None)),
            append: false,
        };

        let v = block_on(deliver_bytes(&lua, &target, b"{\"a\":1}")).unwrap();

        match v {
            Value::String(s) => assert_eq!(s.to_str().unwrap().to_owned(), path.to_str().unwrap()),
            other => panic!("expected a string, got {}", other.type_name()),
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}");
    }

    #[test]
    fn null_target_returns_nil() {
        let lua = Lua::new();
        let v = block_on(deliver_bytes(&lua, &Redirect::Null, b"ignored")).unwrap();
        assert!(v.is_nil());
    }

    #[test]
    fn not_found_does_not_write_to_a_target() {
        let lua = Lua::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent.json");
        let target = Redirect::File {
            path: path.clone(),
            file: Arc::new(Mutex::new(None)),
            append: false,
        };

        let values = block_on(respond(&lua, false, Value::Nil, Some(target))).unwrap();

        let mut iter = values.into_iter();
        let env = match iter.next() {
            Some(Value::Table(t)) => t,
            _ => panic!("first value must be the envelope table"),
        };
        assert!(!env.get::<bool>("ok").unwrap());
        assert!(iter.next().is_none_or(|v| v.is_nil()));
        assert!(!path.exists(), "a not-found must not create the file");
    }

    #[test]
    fn list_data_is_reserialized_for_a_target() {
        let lua = Lua::new();
        let data = lua.create_table().unwrap();
        data.raw_set("objects", lua.create_table().unwrap())
            .unwrap();

        let values = block_on(respond(
            &lua,
            true,
            Value::Table(data),
            Some(Redirect::Capture {
                kind: crate::scripting::redirect::CaptureKind::String,
                id: 0,
            }),
        ))
        .unwrap();

        let second = values.into_iter().nth(1).expect("a second return value");
        match second {
            Value::String(s) => {
                let text = s.to_str().unwrap().to_owned();
                assert!(text.contains("objects"), "{text}");
            }
            other => panic!("expected a string, got {}", other.type_name()),
        }
    }

    #[test]
    fn converts_tag_set_to_a_map() {
        let lua = Lua::new();
        let tags = [
            Tag::builder().key("Env").value("prod").build().unwrap(),
            Tag::builder().key("Owner").value("infra").build().unwrap(),
        ];

        let t = tag_set_to_table(&lua, &tags).unwrap();

        assert_eq!(t.get::<String>("Env").unwrap(), "prod");
        assert_eq!(t.get::<String>("Owner").unwrap(), "infra");
    }

    #[test]
    fn empty_tag_set_is_still_a_table() {
        let lua = Lua::new();
        let t = tag_set_to_table(&lua, &[]).unwrap();
        assert_eq!(t.len().unwrap(), 0);
        assert!(t.get::<Value>("Env").unwrap().is_nil());
    }

    #[test]
    fn empty_tag_value_survives() {
        let lua = Lua::new();
        let tags = [Tag::builder().key("Marker").value("").build().unwrap()];
        let t = tag_set_to_table(&lua, &tags).unwrap();
        assert_eq!(t.get::<String>("Marker").unwrap(), "");
    }

    #[test]
    fn converts_a_map_to_a_tagging_document() {
        let lua = Lua::new();
        let tags = lua.create_table().unwrap();
        tags.raw_set("Owner", "infra").unwrap();
        tags.raw_set("Env", "prod").unwrap();

        let tagging = table_to_tagging(&tags).unwrap();

        let pairs: Vec<(&str, &str)> = tagging
            .tag_set()
            .iter()
            .map(|t| (t.key(), t.value()))
            .collect();
        assert_eq!(pairs, vec![("Env", "prod"), ("Owner", "infra")]);
    }

    #[test]
    fn empty_map_converts_to_an_empty_tagging() {
        let lua = Lua::new();
        let tagging = table_to_tagging(&lua.create_table().unwrap()).unwrap();
        assert!(tagging.tag_set().is_empty());
    }

    #[test]
    fn rejects_non_string_tag_values() {
        let lua = Lua::new();
        let tags = lua.create_table().unwrap();
        tags.raw_set("Count", 1).unwrap();

        let msg = match table_to_tagging(&tags) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("a number is not a tag value"),
        };
        assert!(msg.contains("string keys to string values"), "{msg}");
    }

    #[test]
    fn tag_conversion_round_trips() {
        let lua = Lua::new();
        let original = [
            Tag::builder().key("Env").value("prod").build().unwrap(),
            Tag::builder().key("Team").value("infra").build().unwrap(),
        ];

        let t = tag_set_to_table(&lua, &original).unwrap();
        let back = table_to_tagging(&t).unwrap();

        let pairs: Vec<(&str, &str)> = back
            .tag_set()
            .iter()
            .map(|t| (t.key(), t.value()))
            .collect();
        assert_eq!(pairs, vec![("Env", "prod"), ("Team", "infra")]);
    }

    #[test]
    fn recognises_the_no_such_tag_set_code() {
        use aws_smithy_types::error::ErrorMetadata;

        let no_tags = ErrorMetadata::builder().code("NoSuchTagSet").build();
        assert!(is_no_such_tag_set(&no_tags));

        let denied = ErrorMetadata::builder().code("AccessDenied").build();
        assert!(!is_no_such_tag_set(&denied));

        let unknown = ErrorMetadata::builder().build();
        assert!(!is_no_such_tag_set(&unknown));
    }

    #[test]
    fn rejects_empty_bucket_and_key() {
        let msg = match require_non_empty("bucket", "") {
            Err(e) => e.to_string(),
            Ok(()) => panic!("an empty bucket is not usable"),
        };
        assert!(msg.contains("bucket must not be empty"), "{msg}");
        assert!(require_non_empty("key", "k").is_ok());
    }

    #[test]
    fn no_target_returns_the_data_itself() {
        let lua = Lua::new();
        let data = lua.create_table().unwrap();
        data.raw_set("name", "b").unwrap();

        let values = block_on(respond(&lua, true, Value::Table(data), None)).unwrap();

        match values.into_iter().nth(1) {
            Some(Value::Table(t)) => assert_eq!(t.get::<String>("name").unwrap(), "b"),
            _ => panic!("expected the table back unchanged"),
        }
    }
}
