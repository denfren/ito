use crate::dialect::*;
use crate::error::Unrepresentable;
use crate::template::*;

#[derive(Clone, Debug)]
pub enum NewValue<'a> {
    Literal(&'a str),

    Template(Template),

    Raw(&'a str),

    Bare,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quote {
    Auto,
    Unquoted,
    Single,
    Double,
    Backtick,
}

type R<T> = Result<T, Unrepresentable>;

pub(crate) fn render_new(
    v: &NewValue<'_>,
    d: &Dialect,
    quote: Quote,
) -> R<(String, Option<Template>)> {
    match v {
        NewValue::Literal(s) => {
            let t = Template::literal(*s);
            Ok((render_template(&t, d, quote)?, Some(t)))
        }
        NewValue::Template(t) => Ok((render_template(t, d, quote)?, Some(t.clone()))),
        NewValue::Raw(s) => Ok(((*s).to_string(), None)),
        NewValue::Bare => unreachable!("bare keys have no value text"),
    }
}

fn render_template(t: &Template, d: &Dialect, quote: Quote) -> R<String> {
    let order: &[Quote] = match quote {
        Quote::Auto => &[
            Quote::Unquoted,
            Quote::Single,
            Quote::Double,
            Quote::Backtick,
        ],
        q => &[q],
    };
    let mut first_err = None;
    for q in order {
        match try_quote(t, d, *q) {
            Ok(s) => return Ok(s),
            Err(e) => {
                if first_err.is_none() || *q == Quote::Double {
                    first_err = Some(e);
                }
            }
        }
    }
    Err(first_err.unwrap_or(Unrepresentable::NoSuitableQuote))
}

fn try_quote(t: &Template, d: &Dialect, q: Quote) -> R<String> {
    match q {
        Quote::Auto => unreachable!(),
        Quote::Unquoted => {
            let mut out = String::new();
            for p in t.parts() {
                match p {
                    Part::Lit(s) => {
                        if !s.chars().all(|c| unquoted_safe(c, d)) {
                            return Err(Unrepresentable::NoSuitableQuote);
                        }
                        out.push_str(s);
                    }
                    Part::Var(v) => render_var(v, d, &mut out)?,
                }
            }
            Ok(out)
        }
        Quote::Double => {
            if !d.quotes.double {
                return Err(Unrepresentable::NoSuitableQuote);
            }
            let mut out = String::from("\"");
            for p in t.parts() {
                match p {
                    Part::Lit(s) => double_lit(s, d, &mut out)?,
                    Part::Var(v) => render_var(v, d, &mut out)?,
                }
            }
            out.push('"');
            Ok(out)
        }
        Quote::Single | Quote::Backtick => {
            let (enabled, mark) = if q == Quote::Single {
                (d.quotes.single, '\'')
            } else {
                (d.quotes.backtick, '`')
            };
            if !enabled {
                return Err(Unrepresentable::NoSuitableQuote);
            }
            let Some(text) = t.as_literal() else {
                return Err(Unrepresentable::ExpansionUnavailable);
            };
            if d.escapes == Escapes::Node && text.ends_with('\\') {
                return Err(Unrepresentable::NoSuitableQuote);
            }
            let mut out = String::new();
            out.push(mark);
            for c in text.chars() {
                match c {
                    c if c == mark => return Err(Unrepresentable::NoEscape(c)),
                    '\n' if d.multiline != Multiline::AnyQuoted => {
                        return Err(Unrepresentable::Newline);
                    }
                    '\n' | '\t' => out.push(c),
                    c if c.is_control() => return Err(Unrepresentable::ControlCharacter(c)),
                    c => out.push(c),
                }
            }
            out.push(mark);
            Ok(out)
        }
    }
}

fn unquoted_safe(c: char, d: &Dialect) -> bool {
    !(c.is_whitespace()
        || c.is_control()
        || matches!(c, '#' | '"' | '\'' | '`')
        || (c == '\\' && d.escapes != Escapes::Node)
        || (c == '$' && d.expansion != Expansion::Off))
}

fn escaped_dollar(d: &Dialect, out: &mut String) -> R<()> {
    if d.dollar_escape.backslash || matches!(d.escapes, Escapes::Standard | Escapes::Posix) {
        out.push_str("\\$");
    } else if d.dollar_escape.doubled {
        out.push_str("$$");
    } else {
        return Err(Unrepresentable::NoEscape('$'));
    }
    Ok(())
}

fn double_lit(s: &str, d: &Dialect, out: &mut String) -> R<()> {
    if d.escapes == Escapes::Node {
        return double_lit_node(s, d, out);
    }
    for c in s.chars() {
        match c {
            '\n' => {
                if d.escapes == Escapes::Standard {
                    out.push_str("\\n");
                } else if d.multiline != Multiline::Off {
                    out.push('\n');
                } else {
                    return Err(Unrepresentable::Newline);
                }
            }
            '\r' => {
                if d.escapes == Escapes::Standard {
                    out.push_str("\\r");
                } else {
                    return Err(Unrepresentable::NoEscape('\r'));
                }
            }
            '\t' => {
                if d.escapes == Escapes::Standard {
                    out.push_str("\\t");
                } else {
                    out.push('\t');
                }
            }
            c if c.is_control() => return Err(Unrepresentable::ControlCharacter(c)),
            '"' => {
                if d.escapes == Escapes::None {
                    return Err(Unrepresentable::NoEscape('"'));
                }
                out.push_str("\\\"");
            }
            '\\' => {
                if d.escapes == Escapes::None {
                    out.push('\\');
                } else {
                    out.push_str("\\\\");
                }
            }
            '`' if d.escapes == Escapes::Posix => out.push_str("\\`"),
            '$' if d.expansion != Expansion::Off => escaped_dollar(d, out)?,
            c => out.push(c),
        }
    }
    Ok(())
}

fn double_lit_node(s: &str, d: &Dialect, out: &mut String) -> R<()> {
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push('\t'),
            c if c.is_control() => return Err(Unrepresentable::ControlCharacter(c)),
            '"' => return Err(Unrepresentable::NoEscape('"')),
            '\\' => match chars.peek().copied() {
                None => return Err(Unrepresentable::NoSuitableQuote),
                Some('n') => return Err(Unrepresentable::NoSuitableQuote),
                Some('r') => return Err(Unrepresentable::NoSuitableQuote),
                Some(_) => out.push('\\'),
            },
            '$' if d.expansion != Expansion::Off => escaped_dollar(d, out)?,
            c => out.push(c),
        }
    }
    Ok(())
}

fn render_var(v: &VarRef, d: &Dialect, out: &mut String) -> R<()> {
    let ok_name = {
        let mut cs = v.name.chars();
        matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
            && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if !ok_name {
        return Err(Unrepresentable::InvalidVariableName(v.name.clone()));
    }
    match (&v.op, d.expansion) {
        (_, Expansion::Off) | (Some(_), Expansion::Names) => {
            return Err(Unrepresentable::ExpansionUnavailable);
        }
        _ => {}
    }
    out.push_str("${");
    out.push_str(&v.name);
    if let Some(op) = &v.op {
        if op.if_empty {
            out.push(':');
        }
        out.push(match op.kind {
            OpKind::Default => '-',
            OpKind::Required => '?',
            OpKind::Alternate => '+',
        });
        for p in op.word.parts() {
            match p {
                Part::Lit(s) => {
                    for c in s.chars() {
                        match c {
                            '\\' | '}' | '$' => {
                                out.push('\\');
                                out.push(c);
                            }
                            '\n' if d.multiline == Multiline::Off => {
                                return Err(Unrepresentable::Newline);
                            }
                            '\r' => return Err(Unrepresentable::ControlCharacter(c)),
                            c if c.is_control() && c != '\n' && c != '\t' => {
                                return Err(Unrepresentable::ControlCharacter(c));
                            }
                            c => out.push(c),
                        }
                    }
                }
                Part::Var(inner) => render_var(inner, d, out)?,
            }
        }
    }
    out.push('}');
    Ok(())
}
