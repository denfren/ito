use std::collections::BTreeSet;

const HEADER: &str = "# Corpus files that fail today, as `<path> <kind>`.\n\
    # Generated: YAMLITO_BLESS=1 cargo test -p yamlito --test conformance\n\
    # Kinds: false-reject, decode-error, false-accept.\n";

#[test]
fn corpus() {
    let files = super::common::corpus::corpus_files();
    let mut hard = Vec::new();
    let mut actual = BTreeSet::new();
    let mut skipped = 0;
    for file in &files {
        let Some(text) = file.text() else {
            skipped += 1;
            continue;
        };
        let (tree, errors) = match super::common::catch(|| yamlito::parse_recover(text)) {
            Ok(r) => r,
            Err(p) => {
                hard.push(format!("{}: parse panicked: {p}", file.id));
                continue;
            }
        };
        if tree.emit() != text {
            hard.push(format!("{}: emit() != input", file.id));
        }
        let decoded = if errors.is_empty() {
            match super::common::catch(|| yamlito::Value::from_stream(&tree)) {
                Ok(r) => Some(r.is_ok()),
                Err(p) => {
                    hard.push(format!("{}: decode panicked: {p}", file.id));
                    continue;
                }
            }
        } else {
            None
        };
        let kind = match (file.valid, errors.is_empty(), decoded) {
            (true, false, _) => Some("false-reject"),
            (true, true, Some(false)) => Some("decode-error"),
            (false, true, Some(true)) => Some("false-accept"),
            _ => None,
        };
        if let Some(kind) = kind {
            actual.insert(format!("{} {kind}", file.id));
        }
    }
    assert!(hard.is_empty(), "{}", hard.join("\n"));
    eprintln!(
        "corpus: {} files, {skipped} skipped (not UTF-8)",
        files.len()
    );
    super::common::corpus::check_list(
        "corpus-expected-failures.txt",
        HEADER,
        &actual,
        files.len() - skipped,
    );
}
