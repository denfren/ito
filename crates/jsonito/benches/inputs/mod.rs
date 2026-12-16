#![allow(dead_code)]

use std::fmt::Write as _;

pub fn flat_object(n: usize) -> String {
    let mut out = String::with_capacity(n * 28 + 4);
    out.push_str("{\n");
    for i in 0..n {
        let comma = if i + 1 < n { "," } else { "" };
        writeln!(out, "  \"key{i}\": \"value{i}\"{comma}").unwrap();
    }
    out.push_str("}\n");
    out
}

pub fn flat_array(n: usize) -> String {
    let mut out = String::with_capacity(n * 7 + 2);
    out.push('[');
    for i in 0..n {
        if i > 0 {
            out.push(',');
        }
        write!(out, "{i}").unwrap();
    }
    out.push(']');
    out
}

pub fn nested_arrays(n: usize) -> String {
    format!("{}{}", "[".repeat(n), "]".repeat(n))
}

pub fn nested_objects(n: usize) -> String {
    format!("{}1{}", "{\"a\":".repeat(n), "}".repeat(n))
}

pub fn records(n: usize) -> String {
    const RECORD: &str = "  {\n    // the name\n    \"name\": \"item\",\n    \"enabled\": true,\n    \"limits\": { \"cpu\": 2, \"memory\": 512 },\n    \"tags\": [\"a\", \"b\"] // tags\n  }";
    let mut out = String::from("[\n");
    for i in 0..n {
        out.push_str(RECORD);
        out.push_str(if i + 1 < n { ",\n" } else { "\n" });
    }
    out.push_str("]\n");
    out
}

pub fn json_lines(n: usize) -> String {
    let mut out = String::new();
    for i in 0..n {
        writeln!(out, "{{\"id\": {i}, \"name\": \"row{i}\", \"ok\": true}}").unwrap();
    }
    out
}

pub fn long_string(n: usize) -> String {
    let mut out = String::with_capacity(n + 2);
    out.push('"');
    while out.len() < n {
        out.push_str("abcdefghij\\n\\u00e9");
    }
    out.push('"');
    out
}

pub fn long_number(n: usize) -> String {
    format!("[1{}]", "0".repeat(n))
}

pub fn comment_block(n: usize) -> String {
    let mut out = String::with_capacity(n * 12);
    for i in 0..n {
        writeln!(out, "// note {i}").unwrap();
    }
    out.push_str("{}\n");
    out
}

pub fn junk_lines(n: usize) -> String {
    "@ junk\n".repeat(n)
}

pub fn missing_commas(n: usize) -> String {
    let mut out = String::from("[");
    for i in 0..n {
        write!(out, "{i} ").unwrap();
    }
    out.push(']');
    out
}

pub fn unterminated_strings(n: usize) -> String {
    "[\"abc\n".repeat(n)
}

pub fn unterminated_comments(n: usize) -> String {
    "[/* ".repeat(n)
}
