use crate::ParseOptions;
use crate::ast::*;
use crate::error::{ParseError, ParseErrorKind};
use crate::syntax::{SyntaxKind::*, SyntaxTree};

pub fn diagnostics(tree: &SyntaxTree) -> Vec<ParseError> {
    cap(collect(tree, tree.structure_errors()))
}

pub(crate) fn uncapped(tree: &SyntaxTree, text: &str) -> Vec<ParseError> {
    let stored = tree.structure_errors();
    if stored.len() > ParseOptions::MAX_ERRORS {
        let (_, all) = crate::structure::parse(text, tree.parse_options(), usize::MAX);
        collect(tree, &all)
    } else {
        collect(tree, stored)
    }
}

fn cap(mut all: Vec<ParseError>) -> Vec<ParseError> {
    let mut too_many = None;
    all.retain(|e| {
        let keep = e.kind != ParseErrorKind::TooManyErrors;
        if !keep {
            too_many = Some(e.clone());
        }
        keep
    });
    all.sort_by_key(|e| e.offset);
    if all.len() > ParseOptions::MAX_ERRORS {
        let at = all[ParseOptions::MAX_ERRORS].offset;
        all.truncate(ParseOptions::MAX_ERRORS);
        let mut e = too_many.unwrap_or_else(|| {
            ParseError::with_kind(
                ParseErrorKind::TooManyErrors,
                0,
                "too many errors; the rest are not reported",
            )
        });
        e.offset = at;
        all.push(e);
    } else if let Some(e) = too_many {
        all.push(e);
    }
    all
}

fn collect(tree: &SyntaxTree, layer1: &[ParseError]) -> Vec<ParseError> {
    let o = tree.parse_options();
    let mut out = layer1.to_vec();
    let root = Root::new(tree);
    for e in tree.root().descendants() {
        match e.kind() {
            ATTRIBUTE => {
                if let Some(a) = Attribute::cast(e, root.ctx())
                    && let Some(v) = a.value()
                {
                    expr_tree(&v.parse(), 0, o, &mut out);
                }
            }
            BLOCK => {
                if let Some(b) = Block::cast(e, root.ctx()) {
                    for l in b.labels() {
                        if let Label::String(s) = l {
                            let t = s.template();
                            out.extend(t.errors().iter().cloned());
                            if t.errors().is_empty() && t.literal().is_none() {
                                out.push(ParseError::new(
                                    s.range().start,
                                    "a block label cannot contain `${…}` or `%{…}`",
                                ));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn expr_tree(et: &ExprTree, depth: usize, o: &ParseOptions, out: &mut Vec<ParseError>) {
    out.extend(et.errors().iter().cloned());
    for n in et.tree().root().descendants() {
        let Some(e) = Expr::cast(n, et.ctx()) else {
            continue;
        };
        match e {
            Expr::String(s) => template(&s.template(), depth, o, out),
            Expr::Heredoc(h) => template(&h.template(), depth, o, out),
            _ => {}
        }
    }
}

fn template(t: &Template, depth: usize, o: &ParseOptions, out: &mut Vec<ParseError>) {
    out.extend(t.errors().iter().cloned());
    if depth >= o.effective_max_depth() {
        out.push(ParseError::with_kind(
            ParseErrorKind::DepthLimit {
                max_depth: o.effective_max_depth(),
            },
            t.range().start,
            "templates are nested too deeply",
        ));
        return;
    }

    let mut open: Vec<(&'static str, usize, bool)> = Vec::new();
    for p in t.parts() {
        match p {
            Part::Literal(_) => {}
            Part::Interpolation(s) => match s.expr() {
                Some(et) => expr_tree(&et, depth + 1, o, out),
                None => out.push(ParseError::new(s.range().start, "empty interpolation")),
            },
            Part::Directive(s) => {
                let info = s.directive();
                if info.errors.is_empty() {
                    pairing(&info.keyword, s.range().start, &mut open, out);
                }
                out.extend(info.errors);
                if let Some(et) = s.directive_expr() {
                    expr_tree(&et, depth + 1, o, out);
                }
            }
        }
    }
    for (kw, at, _) in open {
        let end = if kw == "if" { "endif" } else { "endfor" };
        out.push(ParseError::new(
            at,
            format!("`%{{{kw}}}` is never closed: expected `%{{{end}}}`"),
        ));
    }
}

pub fn expr_diagnostics(et: &ExprTree) -> Vec<ParseError> {
    let mut out = Vec::new();
    expr_tree(et, 0, &et.ctx().opts, &mut out);
    cap(out)
}

fn pairing(
    keyword: &str,
    at: usize,
    open: &mut Vec<(&'static str, usize, bool)>,
    out: &mut Vec<ParseError>,
) {
    let mut err = |m: String| out.push(ParseError::new(at, m));
    match keyword {
        "if" => open.push(("if", at, false)),
        "for" => open.push(("for", at, false)),
        "else" => match open.last_mut() {
            Some(("if", _, seen)) if !*seen => *seen = true,
            Some(("if", ..)) => err("`%{else}` appears twice in one `%{if}`".into()),
            _ => err("`%{else}` without a matching `%{if}`".into()),
        },
        "endif" => match open.last() {
            Some(("if", ..)) => {
                open.pop();
            }
            Some(("for", ..)) => {
                err("`%{endif}` while a `%{for}` is open: expected `%{endfor}`".into())
            }
            _ => err("`%{endif}` without a matching `%{if}`".into()),
        },
        "endfor" => match open.last() {
            Some(("for", ..)) => {
                open.pop();
            }
            Some(("if", ..)) => {
                err("`%{endfor}` while an `%{if}` is open: expected `%{endif}`".into())
            }
            _ => err("`%{endfor}` without a matching `%{for}`".into()),
        },
        _ => {}
    }
}
