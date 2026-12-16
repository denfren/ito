#![allow(dead_code)]

pub fn breadth(n: usize) -> String {
    let mut s = String::with_capacity(n * 16);
    for i in 0..n {
        s.push_str(&format!("key{i:05} = {i}\n"));
    }
    s
}

pub fn sections(n: usize) -> String {
    let mut s = String::with_capacity(n * 40);
    for i in 0..n {
        s.push_str(&format!(
            "[section{i:05}]\nname = \"s{i}\"\nvalue = {i}\n\n"
        ));
    }
    s
}

pub fn array_of_tables(n: usize) -> String {
    let mut s = String::with_capacity(n * 50);
    for i in 0..n {
        s.push_str(&format!("[[item]]\nid = {i}\n[item.meta]\nk = \"v\"\n"));
    }
    s
}

pub fn long_array(n: usize) -> String {
    let mut s = String::from("values = [\n");
    for i in 0..n {
        s.push_str(&format!("  {i},\n"));
    }
    s.push_str("]\n");
    s
}

pub fn dotted(n: usize) -> String {
    let mut s = String::with_capacity(n * 20);
    for i in 0..n {
        s.push_str(&format!("t.key{i:05} = {i}\n"));
    }
    s
}

pub fn inline_table(n: usize) -> String {
    let items: Vec<String> = (0..n).map(|i| format!("k{i} = {i}")).collect();
    format!("t = {{ {} }}\n", items.join(", "))
}

pub fn comments(n: usize) -> String {
    let mut s = String::new();
    for i in 0..n {
        s.push_str(&format!("# comment line {i}\n"));
    }
    s.push_str("a = 1 # trailing\n");
    s
}

pub fn deep_arrays(depth: usize) -> String {
    format!("a = {}{}\n", "[".repeat(depth), "]".repeat(depth))
}

pub fn deep_inline(depth: usize) -> String {
    format!("a = {}1{}\n", "{ a = ".repeat(depth), " }".repeat(depth))
}

pub fn deep_dotted_key(depth: usize) -> String {
    format!("{} = 1\n", vec!["a"; depth].join("."))
}

pub fn deep_header(depth: usize) -> String {
    format!("[{}]\nx = 1\n", vec!["a"; depth].join("."))
}

pub fn long_string(n: usize) -> String {
    format!("s = \"{}\"\n", "ab\\n\\u00e9".repeat(n / 9 + 1))
}

pub fn multiline_string(n: usize) -> String {
    let mut s = String::from("s = \"\"\"\n");
    for i in 0..n {
        s.push_str(&format!("line {i}\n"));
    }
    s.push_str("\"\"\"\n");
    s
}

pub fn config(n: usize) -> String {
    let mut s = String::from("# generated\n[package]\nname = \"demo\"\nversion = \"1.0.0\"\n\n");
    for i in 0..n {
        s.push_str(&format!(
            "# service {i}\n[services.s{i}]\nimage = \"registry/s{i}:1.{i}\" # pinned\nports = [{}, {}]\nenabled = true\nweight = {}.5\nstarted = 2024-01-{:02}T10:00:00Z\n\n[services.s{i}.env]\nMODE = \"prod\"\nLEVEL = {}\n\n",
            8000 + i,
            9000 + i,
            i,
            1 + i % 28,
            i % 5
        ));
    }
    s
}
