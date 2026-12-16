use crate::scripting::args::{LuaExt, Methods};
use hclito::quoting::{is_identifier, quote_string};
use hclito::{Document, LayoutOptions, Value as Hv};
use mlua::{AnyUserData, Lua, Table, UserData, UserDataMethods, Value as LuaValue};

use super::value::{self, Fill};
use super::{LAYOUT_KEYS, Result, err, layout_of};
use crate::scripting::codec;
use crate::scripting::opts::Opts;

#[derive(Clone)]
struct Expr(Hv, std::rc::Rc<Fill>);

#[derive(Clone)]
enum Item {
    Attribute {
        name: String,
        expr: Expr,
        comment: Option<String>,
    },
    Block(HclBlock),
}

#[derive(Clone, Default)]
pub struct HclBody {
    items: Vec<Item>,
    header: Option<String>,
}

#[derive(Clone)]
pub struct HclBlock {
    ident: String,
    labels: Vec<String>,
    body: HclBody,
    comment: Option<String>,
}

fn bad(msg: impl std::fmt::Display) -> mlua::Error {
    err(format!("hcl.builder: {msg}"))
}

fn ident(what: &str, name: &str) -> Result<()> {
    if is_identifier(name) {
        Ok(())
    } else {
        Err(bad(format!("{what}: invalid identifier {name:?}")))
    }
}

fn expr_of(lua: &Lua, v: &LuaValue) -> Result<Expr> {
    let data = codec::to_data_for(lua, v, "hcl")?;
    let (hv, fill) =
        value::to_hcl(&data, "").map_err(|m| err(format!("hcl serialize error: {m}")))?;
    Ok(Expr(hv, std::rc::Rc::new(fill)))
}

fn comment_lines(text: &str) -> Result<Vec<String>> {
    if text.contains('\r') {
        return Err(bad("a comment cannot contain a carriage return"));
    }
    Ok(text
        .split('\n')
        .map(|l| {
            if l.is_empty() {
                "#".to_string()
            } else {
                format!("# {l}")
            }
        })
        .collect())
}

impl HclBody {
    fn add_attribute(&mut self, lua: &Lua, name: &str, v: &LuaValue) -> Result<()> {
        ident("attribute name", name)?;
        let dup = self
            .items
            .iter()
            .any(|i| matches!(i, Item::Attribute { name: n, .. } if n == name));
        if dup {
            return Err(bad(format!("duplicate attribute {name:?}")));
        }
        let expr = expr_of(lua, v)?;
        self.items.push(Item::Attribute {
            name: name.to_string(),
            expr,
            comment: None,
        });
        Ok(())
    }

    fn add_comment(&mut self, text: &str) -> Result<()> {
        comment_lines(text)?;
        match self.items.last_mut() {
            None => self.header = Some(text.to_string()),
            Some(Item::Attribute { comment, .. }) => *comment = Some(text.to_string()),
            Some(Item::Block(b)) => b.comment = Some(text.to_string()),
        }
        Ok(())
    }
}

impl HclBlock {
    fn add_comment(&mut self, text: &str) -> Result<()> {
        if self.body.items.is_empty() {
            comment_lines(text)?;
            self.comment = Some(text.to_string());
            Ok(())
        } else {
            self.body.add_comment(text)
        }
    }
}

struct Lay {
    layout: LayoutOptions,
    pad: String,
    nl: &'static str,
    align: bool,
}

impl Lay {
    fn new(layout: LayoutOptions) -> Self {
        let width = layout.indent.unwrap_or(2);
        let nl = layout.newline.map_or("\n", |n| n.as_str());
        let align = layout.align_equals.unwrap_or(false);
        Lay {
            layout,
            pad: " ".repeat(width),
            nl,
            align,
        }
    }
}

fn comment_out(out: &mut String, c: &Option<String>, depth: usize, lay: &Lay) {
    if let Some(c) = c {
        for line in comment_lines(c).unwrap_or_default() {
            out.push_str(&lay.pad.repeat(depth));
            out.push_str(&line);
            out.push_str(lay.nl);
        }
    }
}

fn expr_text(expr: &Expr, depth: usize, lay: &Lay) -> Result<String> {
    let Expr(v, fill) = expr;
    let text = v
        .to_expr_string_with(&lay.layout)
        .map_err(|e| err(format!("hcl.builder: {}", super::build_message(&e))))?;
    let text = fill
        .fill(&text)
        .map_err(|m| err(format!("hcl.builder: {m}")))?;
    let text = text.trim_end_matches(['\n', '\r']);

    if fill.multiline() {
        return Ok(text.to_string());
    }
    let pad = lay.pad.repeat(depth);
    let sep = format!("{}{pad}", lay.nl);
    Ok(text.lines().collect::<Vec<_>>().join(&sep))
}

fn render_body(body: &HclBody, depth: usize, lay: &Lay, out: &mut String) -> Result<()> {
    comment_out(out, &body.header, depth, lay);
    let pad = lay.pad.repeat(depth);

    let mut prev: Option<bool> = None;
    let mut i = 0;
    while i < body.items.len() {
        let is_block = matches!(body.items[i], Item::Block(_));
        if let Some(pb) = prev
            && (pb || is_block)
        {
            out.push_str(lay.nl);
        }
        prev = Some(is_block);
        match &body.items[i] {
            Item::Block(b) => render_block(b, depth, lay, out)?,
            Item::Attribute { .. } => {
                let width = if lay.align {
                    body.items[i..]
                        .iter()
                        .take_while(|x| matches!(x, Item::Attribute { .. }))
                        .filter_map(|x| match x {
                            Item::Attribute { name, expr, .. }
                                if !expr_text(expr, depth, lay).is_ok_and(|t| t.contains('\n')) =>
                            {
                                Some(name.len())
                            }
                            _ => None,
                        })
                        .max()
                        .unwrap_or(0)
                } else {
                    0
                };

                while let Some(Item::Attribute {
                    name,
                    expr,
                    comment,
                }) = body.items.get(i)
                {
                    comment_out(out, comment, depth, lay);
                    let text = expr_text(expr, depth, lay)?;
                    let fill = if text.contains('\n') {
                        0
                    } else {
                        width.saturating_sub(name.len())
                    };
                    out.push_str(&format!(
                        "{pad}{name}{} = {text}{}",
                        " ".repeat(fill),
                        lay.nl
                    ));
                    i += 1;
                }
                continue;
            }
        }
        i += 1;
    }
    Ok(())
}

fn render_block(b: &HclBlock, depth: usize, lay: &Lay, out: &mut String) -> Result<()> {
    let pad = lay.pad.repeat(depth);
    comment_out(out, &b.comment, depth, lay);
    out.push_str(&pad);
    out.push_str(&b.ident);
    for l in &b.labels {
        out.push(' ');
        out.push_str(&quote_string(l));
    }
    out.push_str(" {");
    out.push_str(lay.nl);
    render_body(&b.body, depth + 1, lay, out)?;
    out.push_str(&pad);
    out.push('}');
    out.push_str(lay.nl);
    Ok(())
}

fn checked(text: String) -> Result<String> {
    match Document::parse_recover(&text).diagnostics().first() {
        Some(e) => Err(bad(super::located(
            &text,
            usize::from(e.offset),
            &e.message,
        ))),
        None => Ok(text),
    }
}

impl HclBody {
    pub(crate) fn render(&self, layout: LayoutOptions) -> Result<String> {
        let lay = Lay::new(layout);
        let mut out = String::new();
        render_body(self, 0, &lay, &mut out)?;
        checked(out)
    }
}

impl HclBlock {
    pub(crate) fn render(&self, layout: LayoutOptions) -> Result<String> {
        let lay = Lay::new(layout);
        let mut out = String::new();
        render_block(self, 0, &lay, &mut out)?;
        checked(out)
    }
}

pub(crate) fn item_text(v: &LuaValue, layout: LayoutOptions) -> Option<Result<String>> {
    let LuaValue::UserData(ud) = v else {
        return None;
    };
    if let Ok(b) = ud.borrow::<HclBlock>() {
        return Some(b.render(layout));
    }
    if let Ok(b) = ud.borrow::<HclBody>() {
        return Some(b.render(layout));
    }
    None
}

fn block_arg(v: &LuaValue) -> Result<HclBlock> {
    match v {
        LuaValue::UserData(ud) => ud.borrow::<HclBlock>().map(|b| b.clone()).ok(),
        _ => None,
    }
    .ok_or_else(|| bad("with_block: expected a block (hcl.block(type))"))
}

fn opts_layout(opts: Option<LuaValue>) -> Result<LayoutOptions> {
    Ok(layout_of(&Opts::read(
        "hcl.builder: to_string",
        opts,
        LAYOUT_KEYS,
    )?))
}

impl UserData for HclBody {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "body");
        methods.add_function(
            "with_attribute",
            |lua, (this, name, v): (AnyUserData, String, LuaValue)| {
                this.borrow_mut::<HclBody>()?
                    .add_attribute(lua, &name, &v)?;
                Ok(this)
            },
        );
        methods.add_function("with_block", |_, (this, block): (AnyUserData, LuaValue)| {
            let b = block_arg(&block)?;
            this.borrow_mut::<HclBody>()?.items.push(Item::Block(b));
            Ok(this)
        });
        methods.add_function("with_comment", |_, (this, text): (AnyUserData, String)| {
            this.borrow_mut::<HclBody>()?.add_comment(&text)?;
            Ok(this)
        });
        methods.add_method("to_string", |_, b, opts: Option<LuaValue>| {
            b.render(opts_layout(opts)?)
        });
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, b, ()| {
            b.render(LayoutOptions::default())
        });
    }
}

impl UserData for HclBlock {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let methods = &mut Methods::new(methods, "block");
        methods.add_function("with_label", |_, (this, label): (AnyUserData, String)| {
            this.borrow_mut::<HclBlock>()?.labels.push(label);
            Ok(this)
        });
        methods.add_function(
            "with_attribute",
            |lua, (this, name, v): (AnyUserData, String, LuaValue)| {
                this.borrow_mut::<HclBlock>()?
                    .body
                    .add_attribute(lua, &name, &v)?;
                Ok(this)
            },
        );
        methods.add_function("with_block", |_, (this, block): (AnyUserData, LuaValue)| {
            let b = block_arg(&block)?;
            this.borrow_mut::<HclBlock>()?
                .body
                .items
                .push(Item::Block(b));
            Ok(this)
        });
        methods.add_function("with_comment", |_, (this, text): (AnyUserData, String)| {
            this.borrow_mut::<HclBlock>()?.add_comment(&text)?;
            Ok(this)
        });
        methods.add_method("to_string", |_, b, opts: Option<LuaValue>| {
            b.render(opts_layout(opts)?)
        });
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, b, ()| {
            b.render(LayoutOptions::default())
        });
    }
}

pub fn register(lua: &Lua, module: &Table) -> Result<()> {
    module.set(
        "builder",
        lua.function("hcl.builder", |_, ()| Ok(HclBody::default()))?,
    )?;
    module.set(
        "block",
        lua.function("hcl.block", |_, name: String| {
            ident("block type", &name)?;
            Ok(HclBlock {
                ident: name,
                labels: Vec::new(),
                body: HclBody::default(),
                comment: None,
            })
        })?,
    )?;
    module.set("any", crate::scripting::select::any(lua)?)?;
    Ok(())
}
