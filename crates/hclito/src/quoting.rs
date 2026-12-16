pub fn is_identifier(s: &str) -> bool {
    crate::lexer::is_ident(s)
}

pub fn format_key(k: &str) -> String {
    if is_identifier(k) && !matches!(k, "true" | "false" | "null" | "for") {
        k.to_string()
    } else {
        quote_string(k)
    }
}

pub fn quote_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '$' | '%' if it.peek() == Some(&'{') => {
                out.push(c);
                out.push(c);
            }
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\u{:04X}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn format_key_template(k: &str) -> String {
    if is_identifier(k) && !matches!(k, "true" | "false" | "null" | "for") {
        k.to_string()
    } else {
        quote_template_string(k)
    }
}

pub fn quote_template_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut scan = crate::scan::Scanner::new(s, false);
    let mut start = 0;
    let mut i = 0;
    while i < s.len() {
        let ch = s[i..].chars().next().expect("valid char boundary");
        if ch == '$' || ch == '%' {
            let marker = ch as u8;
            let mut r = 0;
            while s.as_bytes().get(i + r) == Some(&marker) {
                r += 1;
            }
            if s.as_bytes().get(i + r) == Some(&b'{') {
                let brace = i + r;
                if let Some(end) = scan.skip_sequence(brace + 1) {
                    if r == 1 {
                        let valid = ch == '$'
                            || crate::template::directive_info(&s[brace + 1..end - 1], 0)
                                .errors
                                .is_empty();
                        if valid {
                            quote_literal(&s[start..i], &mut out);
                            out.push_str(&s[i..end]);
                            i = end;
                            start = i;
                            continue;
                        }
                        quote_literal(&s[start..i], &mut out);
                        for _ in 0..3 {
                            out.push(ch);
                        }
                        i = brace;
                        start = i;
                        continue;
                    }
                    quote_literal(&s[start..i], &mut out);
                    let encoded = if r == 2 { 2 } else { r + 1 };
                    for _ in 0..encoded {
                        out.push(ch);
                    }
                    i = brace;
                    start = i;
                    continue;
                }
            }
        }
        i += ch.len_utf8();
    }
    quote_literal(&s[start..], &mut out);
    out.push('"');
    out
}

fn quote_literal(s: &str, out: &mut String) {
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '$' | '%' if it.peek() == Some(&'{') => {
                out.push(c);
                out.push(c);
            }
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\u{:04X}", c as u32))
            }
            c => out.push(c),
        }
    }
}
