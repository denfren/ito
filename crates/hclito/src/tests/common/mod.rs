#![allow(dead_code)]

use std::path::{Path, PathBuf};

pub fn tests_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

pub fn corpus_files() -> Vec<(String, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if path
                .extension()
                .is_some_and(|e| e == "tf" || e == "hcl" || e == "t")
                && let Ok(text) = std::fs::read_to_string(&path)
            {
                let id = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((id, text));
            }
        }
    }
    let root = tests_dir();
    let mut out = Vec::new();
    walk(&root, &root.join("hcl"), &mut out);
    walk(&root, &root.join("conformance"), &mut out);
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
