#![allow(dead_code)]

use std::fmt::Write as _;

pub fn flat_body(n: usize) -> String {
    let mut out = String::with_capacity(n * 16);
    for i in 0..n {
        writeln!(out, "key{i} = {i}").unwrap();
    }
    out
}

pub fn flat_tuple(n: usize) -> String {
    let mut out = String::with_capacity(n * 7 + 16);
    out.push_str("list = [");
    for i in 0..n {
        if i > 0 {
            out.push_str(", ");
        }
        write!(out, "{i}").unwrap();
    }
    out.push_str("]\n");
    out
}

pub fn flat_object(n: usize) -> String {
    let mut out = String::with_capacity(n * 16 + 16);
    out.push_str("obj = {\n");
    for i in 0..n {
        writeln!(out, "  k{i} = {i}").unwrap();
    }
    out.push_str("}\n");
    out
}

pub fn labelled_blocks(n: usize) -> String {
    let mut out = String::with_capacity(n * 28);
    for i in 0..n {
        write!(out, "item \"{i}\" {{\n  x = {i}\n}}\n").unwrap();
    }
    out
}

pub fn repeated_blocks(n: usize) -> String {
    let mut out = String::with_capacity(n * 20);
    for i in 0..n {
        write!(out, "rule {{\n  id = {i}\n}}\n").unwrap();
    }
    out
}

pub fn config(n: usize) -> String {
    let mut out = String::with_capacity(n * 420);
    for i in 0..n {
        write!(
            out,
            "# service {i}\n\
             service \"svc{i}\" \"prod\" {{\n\
             \x20 name     = \"web-{i}\"\n\
             \x20 port     = {port} # http\n\
             \x20 enabled  = true\n\
             \x20 image    = \"registry/app:${{var.tag}}-{i}\"\n\
             \x20 tags     = [\"a\", \"b\", \"c{i}\"]\n\
             \x20 limits   = {{\n\
             \x20   cpu    = 2\n\
             \x20   memory = \"512Mi\"\n\
             \x20 }}\n\
             \x20 names    = [for s in var.names : upper(s) if s != \"\"]\n\
             \x20 script   = <<-EOT\n\
             \x20   echo ${{var.name}} {i}\n\
             \x20   exit 0\n\
             \x20 EOT\n\
             \n\
             \x20 /* nested */\n\
             \x20 listener {{\n\
             \x20   protocol = \"http\"\n\
             \x20 }}\n\
             }}\n\n",
            port = 8000 + i % 1000
        )
        .unwrap();
    }
    out
}

pub fn commented(n: usize) -> String {
    let mut out = String::with_capacity(n * 40);
    for i in 0..n {
        writeln!(out, "# about key{i}\nkey{i} = {i} # trailing").unwrap();
    }
    out
}

pub fn long_string(n: usize) -> String {
    format!("s = \"{}\"\n", "x".repeat(n))
}

pub fn heredoc(n: usize) -> String {
    let mut out = String::from("s = <<EOT\n");
    for i in 0..n {
        writeln!(out, "line {i} ${{var.x}}").unwrap();
    }
    out.push_str("EOT\n");
    out
}

pub fn many_interpolations(n: usize) -> String {
    format!("s = \"{}\"\n", "${var.a}".repeat(n))
}

pub fn nested_tuple(n: usize) -> String {
    format!("a = {}1{}\n", "[".repeat(n), "]".repeat(n))
}

pub fn nested_blocks(n: usize) -> String {
    let mut out = "a {\n".repeat(n);
    out.push_str(&"}\n".repeat(n));
    out
}

pub fn nested_parens(n: usize) -> String {
    format!("a = {}1{}\n", "(".repeat(n), ")".repeat(n))
}

pub fn binary_chain(n: usize) -> String {
    format!("a = 1{}\n", " + 1".repeat(n))
}

pub fn attr_chain(n: usize) -> String {
    format!("a = x{}\n", ".a".repeat(n))
}

pub fn nested_template(n: usize) -> String {
    format!("a = \"{}x{}\"\n", "${\"".repeat(n), "\"}".repeat(n))
}

pub fn garbage(n: usize) -> String {
    "? ) = =\n".repeat(n)
}

pub fn unclosed_then_body(n: usize) -> String {
    let mut out = String::from("a = [1, 2\n");
    out.push_str(&flat_body(n));
    out
}
