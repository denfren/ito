#![allow(dead_code)]

use std::path::PathBuf;

pub fn tests_dir() -> PathBuf {
    ito_testkit::tests_dir!()
}

pub fn corpus_files() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (id, path) in ito_testkit::files(&tests_dir()) {
        if !(id.starts_with("hcl/") || id.starts_with("conformance/")) {
            continue;
        }
        if !path
            .extension()
            .is_some_and(|e| e == "tf" || e == "hcl" || e == "t")
        {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            out.push((id, text));
        }
    }
    out.sort();
    assert!(!out.is_empty(), "the test corpus is missing");
    out
}

pub fn corpus() -> Vec<String> {
    let mut texts: Vec<String> = corpus_files().into_iter().map(|(_, t)| t).collect();
    texts.extend(
        [
            "a = 1\n",
            "a = [1, 2, 3]\nb = { x = 1, y = \"two\" }\n",
            "svc \"web\" \"prod\" {\n  port = 80 # http\n  tags = [\"a\", \"b\"]\n}\n",
            "msg = \"hello ${name}, %{ if x }yes%{ else }no%{ endif }!\"\n",
            "doc = <<-EOT\n  indented ${x}\n    more\n  EOT\n",
            "raw = <<EOT\nline\nEOT\nafter = 1\n",
            "f = max(1, 2, [3]...)\ns = a.b[0].*.c\nt = x ? y : z\n",
            "o = { for k, v in m : k => v if v }\nl = [for x in xs : x]\n",
            "/* block */ a = 1 // line\n# hash\n",
            "a = 1\r\nb {\r\n  c = 2\r\n}\r\n",
            "a=1;b=2\n",
            "blk {}\nblk2 { a = 1 }\n",
            "\u{FEFF}a = \"é ü ß\"\n",
            "",
            "\n\n",
        ]
        .map(String::from),
    );
    texts.sort();
    texts.dedup();
    texts
}

#[allow(unused_imports)]
pub use ito_testkit::{Report, Rng, catch};
