use mlua::{AnyUserData, Lua, LuaSerdeExt, Table, Value as LuaValue, Variadic};

use super::expr::{
    BINARY, Expr, For, Heredoc, Key, Lit, MAX_DEPTH, Part, Root, Step, Strip, UNARY, from_value,
    function_ok, name_ok, parse_expr, to_value,
};
use crate::scripting::args::{LuaExt, Methods};
use crate::scripting::ctor::{self, err, items};
use crate::scripting::datum::{self, Fmt};
use crate::scripting::opts::int_of;

fn operand(lua: &Lua, who: &str, what: &str, v: &LuaValue) -> mlua::Result<Expr> {
    if matches!(v, LuaValue::Nil) {
        return Err(err(who, format!("{what} is nil (use `null` for a null)")));
    }
    let data = ctor::data(lua, who, Some(what), v, "hcl")?;
    from_value(&data).map_err(|m| err(who, format!("{what}: {m}")))
}

fn made(lua: &Lua, who: &str, e: Expr) -> mlua::Result<LuaValue> {
    e.check().map_err(|m| err(who, m))?;
    ctor::made(lua, who, to_value(e), Fmt::Hcl)
}

fn fits(who: &str, child: &Expr) -> mlua::Result<()> {
    if child.depth() >= MAX_DEPTH {
        return Err(err(
            who,
            format!("nested more than {MAX_DEPTH} levels deep"),
        ));
    }
    Ok(())
}

fn word(who: &str, what: &str, v: &LuaValue) -> mlua::Result<String> {
    match v {
        LuaValue::String(s) => Ok(s
            .to_str()
            .map_err(|_| err(who, format!("{what} is not valid UTF-8")))?
            .to_string()),
        other => Err(err(
            who,
            format!("{what} must be a string, got {}", other.type_name()),
        )),
    }
}

fn var_name(who: &str, what: &str, v: &LuaValue) -> mlua::Result<String> {
    let s = word(who, what, v)?;
    if !name_ok(&s) {
        return Err(err(who, format!("{what} `{s}` is not a variable name")));
    }
    Ok(s)
}

fn key_of(lua: &Lua, who: &str, what: &str, v: &LuaValue) -> mlua::Result<Key> {
    if let LuaValue::String(s) = v {
        let s = s
            .to_str()
            .map_err(|_| err(who, format!("{what} is not valid UTF-8")))?;
        return Ok(Key::Str(s.to_string()));
    }
    Ok(match operand(lua, who, what, v)? {
        Expr::Lit(Lit::Str(s)) => Key::Str(s),
        Expr::Lit(Lit::Num(n)) => Key::Str(n),
        Expr::Lit(_) => {
            return Err(err(
                who,
                format!("{what} must be a string, a number or an expression"),
            ));
        }
        e => Key::Expr(e),
    })
}

fn template_part(lua: &Lua, who: &str, n: usize, v: &LuaValue) -> mlua::Result<Part> {
    match v {
        LuaValue::String(s) => Ok(Part::Text(
            s.to_str()
                .map_err(|_| err(who, format!("part {n} is not valid UTF-8")))?
                .to_string(),
        )),
        other => {
            let e = operand(lua, who, &format!("part {n}"), other)?;
            fits(who, &e)?;
            Ok(Part::Interp(e, Strip::default()))
        }
    }
}

const FOR_TUPLE: &[&str] = &["key_var", "value_var", "collection", "value", "condition"];
const FOR_OBJECT: &[&str] = &[
    "key_var",
    "value_var",
    "collection",
    "key",
    "value",
    "condition",
    "group",
];

fn for_expr(lua: &Lua, who: &str, t: &Table, object: bool) -> mlua::Result<LuaValue> {
    let allowed = if object { FOR_OBJECT } else { FOR_TUPLE };
    for pair in t.pairs::<LuaValue, LuaValue>() {
        let (k, _) = pair?;
        match &k {
            LuaValue::String(s) if allowed.contains(&&*s.to_str()?) => {}
            LuaValue::String(s) => {
                return Err(err(
                    who,
                    format!(
                        "unknown field `{}`; the fields are {}",
                        s.to_str()?,
                        allowed.join(", ")
                    ),
                ));
            }
            _ => {
                return Err(err(
                    who,
                    format!("expected named fields: {}", allowed.join(", ")),
                ));
            }
        }
    }
    let get = |name: &str| -> mlua::Result<Option<LuaValue>> {
        Ok(match t.get::<LuaValue>(name)? {
            LuaValue::Nil => None,
            v => Some(v),
        })
    };
    let need = |name: &str| -> mlua::Result<LuaValue> {
        get(name)?.ok_or_else(|| err(who, format!("`{name}` is missing")))
    };
    let value_var = var_name(who, "`value_var`", &need("value_var")?)?;
    let key_var = get("key_var")?
        .map(|v| var_name(who, "`key_var`", &v))
        .transpose()?;
    if key_var.as_deref() == Some(value_var.as_str()) {
        return Err(err(who, "`key_var` and `value_var` are the same name"));
    }
    let collection = operand(lua, who, "`collection`", &need("collection")?)?;
    let value = operand(lua, who, "`value`", &need("value")?)?;
    let key = if object {
        Some(operand(lua, who, "`key`", &need("key")?)?)
    } else {
        None
    };
    let cond = get("condition")?
        .map(|v| operand(lua, who, "`condition`", &v))
        .transpose()?;
    let group = match get("group")? {
        None => false,
        Some(LuaValue::Boolean(b)) => b,
        Some(other) => {
            return Err(err(
                who,
                format!("`group` must be a boolean, got {}", other.type_name()),
            ));
        }
    };
    made(
        lua,
        who,
        Expr::For(Box::new(For {
            key_var,
            value_var,
            collection,
            key,
            value,
            group,
            cond,
        })),
    )
}

pub fn register(lua: &Lua, module: &Table) -> mlua::Result<()> {
    module.set(
        "traversal",
        lua.function("hcl.traversal", |lua, root: LuaValue| {
            const W: &str = "hcl.traversal";
            let root = match &root {
                LuaValue::String(_) => Root::Name(var_name(W, "the root", &root)?),
                other => match operand(lua, W, "the root", other)? {
                    Expr::Lit(_) => {
                        return Err(err(
                            W,
                            "the root is a variable name (a string) or an expression",
                        ));
                    }
                    Expr::Traversal { root, steps } if steps.is_empty() => root,
                    e => Root::Expr(Box::new(e)),
                },
            };
            made(
                lua,
                W,
                Expr::Traversal {
                    root,
                    steps: vec![],
                },
            )
        })?,
    )?;
    module.set(
        "call",
        lua.function(
            "hcl.call",
            |lua, (name, args): (LuaValue, Variadic<LuaValue>)| {
                const W: &str = "hcl.call";
                let name = word(W, "the function name", &name)?;
                if !function_ok(&name) {
                    return Err(err(
                        W,
                        format!("`{name}` is not a function name (names joined by `::`)"),
                    ));
                }
                let args = args
                    .iter()
                    .enumerate()
                    .map(|(i, a)| operand(lua, W, &format!("argument {}", i + 1), a))
                    .collect::<mlua::Result<Vec<_>>>()?;
                made(
                    lua,
                    W,
                    Expr::Call {
                        name,
                        args,
                        expand: false,
                    },
                )
            },
        )?,
    )?;
    module.set(
        "template",
        lua.function("hcl.template", |lua, parts: Variadic<LuaValue>| {
            const W: &str = "hcl.template";
            let parts = parts
                .iter()
                .enumerate()
                .map(|(i, p)| template_part(lua, W, i + 1, p))
                .collect::<mlua::Result<Vec<_>>>()?;
            made(
                lua,
                W,
                Expr::Template {
                    parts,
                    heredoc: None,
                },
            )
        })?,
    )?;
    module.set(
        "conditional",
        lua.function(
            "hcl.conditional",
            |lua, (c, t, f): (LuaValue, LuaValue, LuaValue)| {
                const W: &str = "hcl.conditional";
                made(
                    lua,
                    W,
                    Expr::Cond(
                        Box::new(operand(lua, W, "the condition", &c)?),
                        Box::new(operand(lua, W, "the true value", &t)?),
                        Box::new(operand(lua, W, "the false value", &f)?),
                    ),
                )
            },
        )?,
    )?;
    module.set(
        "unop",
        lua.function("hcl.unop", |lua, (op, x): (LuaValue, LuaValue)| {
            const W: &str = "hcl.unop";
            let op = word(W, "the operator", &op)?;
            if !UNARY.contains(&op.as_str()) {
                return Err(err(
                    W,
                    format!(
                        "`{op}` is not a unary operator (one of {})",
                        UNARY.join(" ")
                    ),
                ));
            }
            made(
                lua,
                W,
                Expr::Unary(op, Box::new(operand(lua, W, "the operand", &x)?)),
            )
        })?,
    )?;
    module.set(
        "binop",
        lua.function(
            "hcl.binop",
            |lua, (a, op, b): (LuaValue, LuaValue, LuaValue)| {
                const W: &str = "hcl.binop";
                let op = word(W, "the operator", &op)?;
                if !BINARY.contains(&op.as_str()) {
                    return Err(err(
                        W,
                        format!(
                            "`{op}` is not a binary operator (one of {})",
                            BINARY.join(" ")
                        ),
                    ));
                }
                made(
                    lua,
                    W,
                    Expr::Binary(
                        Box::new(operand(lua, W, "the left operand", &a)?),
                        op,
                        Box::new(operand(lua, W, "the right operand", &b)?),
                    ),
                )
            },
        )?,
    )?;
    module.set(
        "paren",
        lua.function("hcl.paren", |lua, x: LuaValue| {
            const W: &str = "hcl.paren";
            made(
                lua,
                W,
                Expr::Paren(Box::new(operand(lua, W, "the expression", &x)?)),
            )
        })?,
    )?;
    module.set(
        "tuple",
        lua.function("hcl.tuple", |lua, t: Table| {
            const W: &str = "hcl.tuple";
            let elements = items(W, &t)?
                .iter()
                .enumerate()
                .map(|(i, v)| operand(lua, W, &format!("element {}", i + 1), v))
                .collect::<mlua::Result<Vec<_>>>()?;
            made(lua, W, Expr::Tuple(elements))
        })?,
    )?;
    module.set(
        "object",
        lua.function("hcl.object", |lua, t: Table| {
            const W: &str = "hcl.object";
            let mut entries = Vec::new();
            for (i, entry) in items(W, &t)?.iter().enumerate() {
                let n = i + 1;
                let LuaValue::Table(e) = entry else {
                    return Err(err(W, format!("entry {n} must be a pair {{key, value}}")));
                };
                let parts = items(W, e)?;
                let [k, v] = parts.as_slice() else {
                    return Err(err(W, format!("entry {n} must be a pair {{key, value}}")));
                };
                let key = key_of(lua, W, &format!("the key of entry {n}"), k)?;
                let value = operand(lua, W, &format!("the value of entry {n}"), v)?;
                entries.push((key, value));
            }
            made(lua, W, Expr::Object(entries))
        })?,
    )?;
    module.set(
        "for_tuple",
        lua.function("hcl.for_tuple", |lua, t: Table| {
            for_expr(lua, "hcl.for_tuple", &t, false)
        })?,
    )?;
    module.set(
        "for_object",
        lua.function("hcl.for_object", |lua, t: Table| {
            for_expr(lua, "hcl.for_object", &t, true)
        })?,
    )?;
    module.set(
        "parse_expr",
        lua.function("hcl.parse_expr", |lua, text: String| {
            match parse_expr(&text) {
                Ok(e) => ctor::made(
                    lua,
                    "hcl.parse_expr",
                    super::expr::plain_value(&e).unwrap_or_else(|| to_value(e)),
                    Fmt::Hcl,
                ),
                Err((at, m)) => Err(mlua::Error::runtime(super::located(
                    &text,
                    at,
                    &format!("hcl.parse_expr: {m}"),
                ))),
            }
        })?,
    )?;
    Ok(())
}

fn change(
    ud: &AnyUserData,
    name: &str,
    applies: &str,
    kind: &str,
    f: impl FnOnce(&mut Expr) -> mlua::Result<()>,
) -> mlua::Result<()> {
    let node = datum::node_of(ud).ok_or_else(|| mlua::Error::runtime("not a value"))?;
    match node.expr_cell() {
        Some(cell) if cell.kind() == kind => cell.with_mut(f),
        _ => Err(mlua::Error::runtime(format!(
            "{name}(): applies to {applies}, this is a {}",
            node.type_name()
        ))),
    }
}

fn last_sequence(parts: &mut [Part]) -> Option<&mut Strip> {
    match parts.last_mut()? {
        Part::Interp(_, s)
        | Part::If(_, s)
        | Part::Else(s)
        | Part::EndIf(s)
        | Part::EndFor(s)
        | Part::For { strip: s, .. } => Some(s),
        Part::Text(_) => None,
    }
}

pub(crate) fn add_methods<T, M: mlua::UserDataMethods<T>>(methods: &mut Methods<'_, M>) {
    const TRAV: &str = "a traversal (hcl.traversal)";
    const CALL: &str = "a call (hcl.call)";
    const TPL: &str = "a template (hcl.template)";
    const TUP: &str = "a tuple (hcl.tuple)";
    const OBJ: &str = "an object (hcl.object)";
    const FOR: &str = "a for expression (hcl.for_tuple, hcl.for_object)";

    methods.add_function("attr", |_, (ud, name): (AnyUserData, LuaValue)| {
        let name = word("attr()", "the name", &name)?;
        if !hclito::quoting::is_identifier(&name) {
            return Err(err("attr()", format!("`{name}` is not an attribute name")));
        }
        change(&ud, "attr", TRAV, "traversal", |e| {
            if let Expr::Traversal { steps, .. } = e {
                steps.push(Step::Attr(name));
            }
            Ok(())
        })?;
        Ok(ud)
    });
    methods.add_function("index", |lua, (ud, x): (AnyUserData, LuaValue)| {
        let x = operand(lua, "index()", "the index", &x)?;
        fits("index()", &x)?;
        change(&ud, "index", TRAV, "traversal", |e| {
            if let Expr::Traversal { steps, .. } = e {
                steps.push(Step::Index(x));
            }
            Ok(())
        })?;
        Ok(ud)
    });
    methods.add_function("legacy_index", |_, (ud, n): (AnyUserData, LuaValue)| {
        let n = match int_of(&n) {
            Some(n) if n >= 0 => n,
            _ => return Err(err("legacy_index()", "expected an integer >= 0")),
        };
        change(&ud, "legacy_index", TRAV, "traversal", |e| {
            if let Expr::Traversal { steps, .. } = e {
                steps.push(Step::Legacy(n.to_string()));
            }
            Ok(())
        })?;
        Ok(ud)
    });
    methods.add_function("splat", |_, ud: AnyUserData| {
        change(&ud, "splat", TRAV, "traversal", |e| {
            if let Expr::Traversal { steps, .. } = e {
                steps.push(Step::Splat);
            }
            Ok(())
        })?;
        Ok(ud)
    });
    methods.add_function("attr_splat", |_, ud: AnyUserData| {
        change(&ud, "attr_splat", TRAV, "traversal", |e| {
            if let Expr::Traversal { steps, .. } = e {
                steps.push(Step::AttrSplat);
            }
            Ok(())
        })?;
        Ok(ud)
    });

    methods.add_function("arg", |lua, (ud, x): (AnyUserData, LuaValue)| {
        let x = operand(lua, "arg()", "the argument", &x)?;
        fits("arg()", &x)?;
        change(&ud, "arg", CALL, "call", |e| {
            if let Expr::Call { args, expand, .. } = e {
                if *expand {
                    return Err(err("arg()", "the last argument is expanded already"));
                }
                args.push(x);
            }
            Ok(())
        })?;
        Ok(ud)
    });
    methods.add_function("expand", |_, ud: AnyUserData| {
        change(&ud, "expand", CALL, "call", |e| {
            if let Expr::Call { args, expand, .. } = e {
                if args.is_empty() {
                    return Err(err("expand()", "there is no argument to expand"));
                }
                *expand = true;
            }
            Ok(())
        })?;
        Ok(ud)
    });

    methods.add_function("text", |_, (ud, s): (AnyUserData, LuaValue)| {
        let s = word("text()", "the text", &s)?;
        change(&ud, "text", TPL, "template", |e| {
            if let Expr::Template { parts, .. } = e {
                parts.push(Part::Text(s));
            }
            Ok(())
        })?;
        Ok(ud)
    });
    methods.add_function("interp", |lua, (ud, x): (AnyUserData, LuaValue)| {
        let x = operand(lua, "interp()", "the expression", &x)?;
        fits("interp()", &x)?;
        change(&ud, "interp", TPL, "template", |e| {
            if let Expr::Template { parts, .. } = e {
                parts.push(Part::Interp(x, Strip::default()));
            }
            Ok(())
        })?;
        Ok(ud)
    });
    methods.add_function("if_", |lua, (ud, x): (AnyUserData, LuaValue)| {
        let x = operand(lua, "if_()", "the condition", &x)?;
        fits("if_()", &x)?;
        change(&ud, "if_", TPL, "template", |e| {
            if let Expr::Template { parts, .. } = e {
                parts.push(Part::If(x, Strip::default()));
            }
            Ok(())
        })?;
        Ok(ud)
    });
    for (name, make) in [
        ("else_", Part::Else as fn(Strip) -> Part),
        ("endif", Part::EndIf),
        ("endfor", Part::EndFor),
    ] {
        methods.add_function(name, move |_, ud: AnyUserData| {
            change(&ud, name, TPL, "template", |e| {
                if let Expr::Template { parts, .. } = e {
                    parts.push(make(Strip::default()));
                }
                Ok(())
            })?;
            Ok(ud)
        });
    }
    methods.add_function(
        "for_",
        |lua,
         (ud, value_var, collection, key_var): (
            AnyUserData,
            LuaValue,
            LuaValue,
            Option<LuaValue>,
        )| {
            const W: &str = "for_()";
            let value = var_name(W, "the variable", &value_var)?;
            let key = match key_var {
                None | Some(LuaValue::Nil) => None,
                Some(k) => Some(var_name(W, "the key variable", &k)?),
            };
            let collection = operand(lua, W, "the collection", &collection)?;
            fits(W, &collection)?;
            change(&ud, "for_", TPL, "template", |e| {
                if let Expr::Template { parts, .. } = e {
                    parts.push(Part::For {
                        key,
                        value,
                        collection,
                        strip: Strip::default(),
                    });
                }
                Ok(())
            })?;
            Ok(ud)
        },
    );
    for (name, left) in [("trim_left", true), ("trim_right", false)] {
        methods.add_function(name, move |_, ud: AnyUserData| {
            change(&ud, name, TPL, "template", |e| {
                if let Expr::Template { parts, .. } = e {
                    let Some(s) = last_sequence(parts) else {
                        return Err(err(
                            &format!("{name}()"),
                            "the last part is not an interpolation or a directive",
                        ));
                    };
                    if left {
                        s.left = true;
                    } else {
                        s.right = true;
                    }
                }
                Ok(())
            })?;
            Ok(ud)
        });
    }
    methods.add_function(
        "heredoc",
        |_, (ud, marker, indent): (AnyUserData, Option<LuaValue>, Option<LuaValue>)| {
            const W: &str = "heredoc()";
            let marker = match marker {
                None | Some(LuaValue::Nil) => "EOT".to_string(),
                Some(m) => word(W, "the marker", &m)?,
            };
            if !hclito::quoting::is_identifier(&marker) {
                return Err(err(
                    W,
                    format!("`{marker}` is not a marker (an identifier, such as EOT)"),
                ));
            }
            let indent = match indent {
                None | Some(LuaValue::Nil) => false,
                Some(LuaValue::Boolean(b)) => b,
                Some(other) => {
                    return Err(err(
                        W,
                        format!("`indent` must be a boolean, got {}", other.type_name()),
                    ));
                }
            };
            change(&ud, "heredoc", TPL, "template", |e| {
                if let Expr::Template { heredoc, .. } = e {
                    *heredoc = Some(Heredoc { marker, indent });
                }
                Ok(())
            })?;
            Ok(ud)
        },
    );
    methods.add_function("quoted", |_, ud: AnyUserData| {
        change(&ud, "quoted", TPL, "template", |e| {
            if let Expr::Template { heredoc, .. } = e {
                *heredoc = None;
            }
            Ok(())
        })?;
        Ok(ud)
    });

    methods.add_function("push", |lua, (ud, x): (AnyUserData, LuaValue)| {
        let x = operand(lua, "push()", "the element", &x)?;
        fits("push()", &x)?;
        change(&ud, "push", TUP, "tuple", |e| {
            if let Expr::Tuple(items) = e {
                items.push(x);
            }
            Ok(())
        })?;
        Ok(ud)
    });
    methods.add_function(
        "set",
        |lua, (ud, k, v): (AnyUserData, LuaValue, LuaValue)| {
            let k = key_of(lua, "set()", "the key", &k)?;
            let v = operand(lua, "set()", "the value", &v)?;
            fits("set()", &v)?;
            change(&ud, "set", OBJ, "object", |e| {
                if let Expr::Object(entries) = e {
                    entries.push((k, v));
                }
                Ok(())
            })?;
            Ok(ud)
        },
    );

    methods.add_function("when", |lua, (ud, x): (AnyUserData, LuaValue)| {
        let x = operand(lua, "when()", "the condition", &x)?;
        fits("when()", &x)?;
        change(&ud, "when", FOR, "for", |e| {
            if let Expr::For(f) = e {
                f.cond = Some(x);
            }
            Ok(())
        })?;
        Ok(ud)
    });
    methods.add_function("group", |_, ud: AnyUserData| {
        change(&ud, "group", FOR, "for", |e| {
            if let Expr::For(f) = e {
                if f.key.is_none() {
                    return Err(err(
                        "group()",
                        "grouping is for the object form (hcl.for_object)",
                    ));
                }
                f.group = true;
            }
            Ok(())
        })?;
        Ok(ud)
    });
}

fn child(lua: &Lua, e: &Expr) -> mlua::Result<LuaValue> {
    ctor::made(lua, "hcl", to_value(e.clone()), Fmt::Hcl)
}

fn list(lua: &Lua, items: Vec<LuaValue>) -> mlua::Result<LuaValue> {
    let t = lua.create_table_with_capacity(items.len(), 0)?;
    for (i, v) in items.into_iter().enumerate() {
        t.raw_set(i + 1, v)?;
    }
    t.set_metatable(Some(lua.array_metatable()))?;
    Ok(LuaValue::Table(t))
}

fn strip_fields(t: &Table, s: &Strip) -> mlua::Result<()> {
    if s.left {
        t.set("trim_left", true)?;
    }
    if s.right {
        t.set("trim_right", true)?;
    }
    Ok(())
}

fn reflect(
    lua: &Lua,
    ud: &AnyUserData,
    f: impl FnOnce(&Lua, &Expr) -> mlua::Result<LuaValue>,
) -> mlua::Result<LuaValue> {
    let Some(node) = datum::node_of(ud) else {
        return Ok(LuaValue::Nil);
    };
    node.with_expr(|e| f(lua, e)).unwrap_or(Ok(LuaValue::Nil))
}

fn text_value(lua: &Lua, s: &str) -> mlua::Result<LuaValue> {
    Ok(LuaValue::String(lua.create_string(s)?))
}

pub(crate) fn add_accessors<T, M: mlua::UserDataMethods<T>>(methods: &mut Methods<'_, M>) {
    methods.add_function("root", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Traversal {
                root: Root::Name(n),
                ..
            } => text_value(lua, n),
            Expr::Traversal {
                root: Root::Expr(r),
                ..
            } => child(lua, r),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("steps", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| {
            let Expr::Traversal { steps, .. } = e else {
                return Ok(LuaValue::Nil);
            };
            let mut out = Vec::new();
            for s in steps {
                let t = lua.create_table()?;
                match s {
                    Step::Attr(n) => {
                        t.set("kind", "attr")?;
                        t.set("name", n.as_str())?;
                    }
                    Step::Index(i) => {
                        t.set("kind", "index")?;
                        t.set("index", child(lua, i)?)?;
                    }
                    Step::Legacy(d) => {
                        t.set("kind", "legacy_index")?;
                        t.set("index", d.parse::<i64>().unwrap_or(0))?;
                    }
                    Step::Splat => t.set("kind", "splat")?,
                    Step::AttrSplat => t.set("kind", "attr_splat")?,
                }
                out.push(LuaValue::Table(t));
            }
            list(lua, out)
        })
    });
    methods.add_function("name", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Call { name, .. } => text_value(lua, name),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("args", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Call { args, .. } => list(
                lua,
                args.iter()
                    .map(|a| child(lua, a))
                    .collect::<mlua::Result<_>>()?,
            ),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("expands", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |_, e| match e {
            Expr::Call { expand, .. } => Ok(LuaValue::Boolean(*expand)),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("parts", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| {
            let Expr::Template { parts, .. } = e else {
                return Ok(LuaValue::Nil);
            };
            let mut out = Vec::new();
            for p in parts {
                let t = lua.create_table()?;
                match p {
                    Part::Text(s) => {
                        t.set("kind", "text")?;
                        t.set("text", s.as_str())?;
                    }
                    Part::Interp(x, s) => {
                        t.set("kind", "interp")?;
                        t.set("expr", child(lua, x)?)?;
                        strip_fields(&t, s)?;
                    }
                    Part::If(x, s) => {
                        t.set("kind", "if")?;
                        t.set("condition", child(lua, x)?)?;
                        strip_fields(&t, s)?;
                    }
                    Part::Else(s) => {
                        t.set("kind", "else")?;
                        strip_fields(&t, s)?;
                    }
                    Part::EndIf(s) => {
                        t.set("kind", "endif")?;
                        strip_fields(&t, s)?;
                    }
                    Part::EndFor(s) => {
                        t.set("kind", "endfor")?;
                        strip_fields(&t, s)?;
                    }
                    Part::For {
                        key,
                        value,
                        collection,
                        strip,
                    } => {
                        t.set("kind", "for")?;
                        if let Some(k) = key {
                            t.set("key_var", k.as_str())?;
                        }
                        t.set("value_var", value.as_str())?;
                        t.set("collection", child(lua, collection)?)?;
                        strip_fields(&t, strip)?;
                    }
                }
                out.push(LuaValue::Table(t));
            }
            list(lua, out)
        })
    });
    methods.add_function("heredoc_marker", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Template {
                heredoc: Some(h), ..
            } => text_value(lua, &h.marker),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("condition", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Cond(c, ..) => child(lua, c),
            Expr::For(f) => f.cond.as_ref().map_or(Ok(LuaValue::Nil), |c| child(lua, c)),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("if_true", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Cond(_, t, _) => child(lua, t),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("if_false", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Cond(_, _, f) => child(lua, f),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("op", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Unary(op, _) | Expr::Binary(_, op, _) => text_value(lua, op),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("operand", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Unary(_, x) => child(lua, x),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("lhs", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Binary(a, ..) => child(lua, a),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("rhs", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Binary(_, _, b) => child(lua, b),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("inner", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Paren(x) => child(lua, x),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("elements", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::Tuple(items) => list(
                lua,
                items
                    .iter()
                    .map(|x| child(lua, x))
                    .collect::<mlua::Result<_>>()?,
            ),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("entries", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| {
            let Expr::Object(entries) = e else {
                return Ok(LuaValue::Nil);
            };
            let mut out = Vec::new();
            for (k, v) in entries {
                let t = lua.create_table()?;
                match k {
                    Key::Str(s) => t.set("key", s.as_str())?,
                    Key::Expr(x) => t.set("key", child(lua, x)?)?,
                }
                t.set("value", child(lua, v)?)?;
                out.push(LuaValue::Table(t));
            }
            list(lua, out)
        })
    });
    methods.add_function("key_var", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::For(f) => f
                .key_var
                .as_deref()
                .map_or(Ok(LuaValue::Nil), |k| text_value(lua, k)),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("value_var", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::For(f) => text_value(lua, &f.value_var),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("collection", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::For(f) => child(lua, &f.collection),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("result_key", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::For(f) => f.key.as_ref().map_or(Ok(LuaValue::Nil), |k| child(lua, k)),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("result_value", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |lua, e| match e {
            Expr::For(f) => child(lua, &f.value),
            _ => Ok(LuaValue::Nil),
        })
    });
    methods.add_function("grouped", |lua, ud: AnyUserData| {
        reflect(lua, &ud, |_, e| match e {
            Expr::For(f) => Ok(LuaValue::Boolean(f.group)),
            _ => Ok(LuaValue::Nil),
        })
    });
}
