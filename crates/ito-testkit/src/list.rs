use std::collections::BTreeSet;
use std::path::Path;

pub fn blessing(env_var: &str) -> bool {
    std::env::var_os(env_var).is_some_and(|v| v == "1")
}

pub fn read_list(path: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect()
}

pub fn check_list(env_var: &str, path: &Path, header: &str, actual: &BTreeSet<String>) {
    check_list_with(env_var, path, header, actual, |e| e.to_string(), "");
}

pub fn check_list_with(
    env_var: &str,
    path: &Path,
    header: &str,
    actual: &BTreeSet<String>,
    describe: impl Fn(&str) -> String,
    context: &str,
) {
    if blessing(env_var) {
        let mut text = String::from(header);
        for line in actual {
            text.push_str(line);
            text.push('\n');
        }
        std::fs::write(path, text).expect("write list");
        panic!(
            "rewrote {} from {env_var}; review the diff and re-run without {env_var}",
            path.display()
        );
    }
    let expected = read_list(path);
    let render = |set: &mut dyn Iterator<Item = &String>| {
        set.map(|e| format!("  {}", describe(e)))
            .collect::<Vec<_>>()
    };
    let new = render(&mut actual.difference(&expected));
    let fixed = render(&mut expected.difference(actual));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut msg = String::new();
    if !new.is_empty() {
        msg += &format!("{} new entr(ies):\n{}\n", new.len(), new.join("\n"));
    }
    if !fixed.is_empty() {
        msg += &format!(
            "{} entr(ies) no longer apply; remove them from {name} (or re-bless):\n{}\n",
            fixed.len(),
            fixed.join("\n")
        );
    }
    assert!(
        msg.is_empty(),
        "{msg}({context}{}{} listed in {name}; {env_var}=1 rewrites it, review the diff)",
        if context.is_empty() { "" } else { ", " },
        expected.len()
    );
}
