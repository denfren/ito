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
    check_list_inner(env_var, path, header, actual, None, describe, context);
}

/// Like [`check_list`], but also guards that at least `expected_min` cases
/// were examined. Callers pass the number of cases they actually ran as
/// `checked`; a fixture set that silently shrinks below `expected_min` fails
/// even when the expected-failure list itself is empty.
pub fn check_list_checked(
    env_var: &str,
    path: &Path,
    header: &str,
    actual: &BTreeSet<String>,
    checked: usize,
    expected_min: usize,
) {
    check_list_checked_with(
        env_var,
        path,
        header,
        actual,
        checked,
        expected_min,
        |e| e.to_string(),
        "",
    );
}

#[allow(clippy::too_many_arguments)]
pub fn check_list_checked_with(
    env_var: &str,
    path: &Path,
    header: &str,
    actual: &BTreeSet<String>,
    checked: usize,
    expected_min: usize,
    describe: impl Fn(&str) -> String,
    context: &str,
) {
    check_list_inner(
        env_var,
        path,
        header,
        actual,
        Some((checked, expected_min)),
        describe,
        context,
    );
}

fn check_list_inner(
    env_var: &str,
    path: &Path,
    header: &str,
    actual: &BTreeSet<String>,
    counts: Option<(usize, usize)>,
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
    if let Some((checked, expected_min)) = counts {
        assert!(
            checked >= expected_min,
            "checked {checked} cases, expected at least {expected_min} ({context}{}{} listed in {})",
            if context.is_empty() { "" } else { ", " },
            actual.len(),
            path.file_name().unwrap_or_default().to_string_lossy()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn temp(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "ito-testkit-{}-{name}-{}.txt",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        p
    }

    const UNSET_BLESS: &str = "ITO_TESTKIT_SELFTEST_BLESS_UNSET_7f4a";

    #[test]
    fn read_list_ignores_blanks_and_comments_and_missing_files() {
        let path = temp("read");
        std::fs::write(&path, "# heading\n b \n\n a\n# tail\n").unwrap();
        let got = read_list(&path);
        assert_eq!(
            got.into_iter().collect::<Vec<_>>(),
            ["a".to_string(), "b".to_string()]
        );
        std::fs::remove_file(&path).unwrap();
        assert!(read_list(&path).is_empty());
    }

    #[test]
    fn check_list_matches_and_fails_in_both_directions() {
        let path = temp("check");
        std::fs::write(&path, "# list\na\n").unwrap();
        let set = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();

        check_list(UNSET_BLESS, &path, "# list\n", &set(&["a"]));

        let msg = crate::catch(|| check_list(UNSET_BLESS, &path, "# list\n", &set(&["a", "b"])))
            .unwrap_err();
        assert!(msg.contains("1 new entr(ies)"), "{msg}");
        assert!(msg.contains("  b"), "{msg}");

        let msg =
            crate::catch(|| check_list(UNSET_BLESS, &path, "# list\n", &set(&[]))).unwrap_err();
        assert!(msg.contains("1 entr(ies) no longer apply"), "{msg}");
        assert!(msg.contains("  a"), "{msg}");

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn check_list_checked_enforces_expected_min() {
        let path = temp("checked");
        std::fs::write(&path, "# list\n").unwrap();
        let empty = BTreeSet::new();

        let msg = crate::catch(|| check_list_checked(UNSET_BLESS, &path, "# list\n", &empty, 3, 5))
            .unwrap_err();
        assert!(
            msg.contains("checked 3 cases, expected at least 5"),
            "{msg}"
        );

        check_list_checked(UNSET_BLESS, &path, "# list\n", &empty, 5, 5);
        check_list_checked(UNSET_BLESS, &path, "# list\n", &empty, 6, 5);

        std::fs::remove_file(&path).unwrap();
    }
}
