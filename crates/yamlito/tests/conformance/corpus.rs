use std::collections::{BTreeMap, BTreeSet};

const HEADER: &str = "# Corpus files that fail today, as `<path> <kind> -- <reason>`.\n\
    # Generated: YAMLITO_BLESS=1 cargo test -p yamlito --test conformance\n\
    # Kinds: false-reject, decode-error, false-accept.\n\
    # Every entry needs a reviewed reason after ` -- `.\n";

#[test]
fn corpus() {
    let files = super::common::corpus::corpus_files();
    let mut hard = Vec::new();
    let mut actual = BTreeSet::new();
    let mut invalid_errors = BTreeMap::new();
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
        if !file.valid
            && let Some(error) = errors.first()
        {
            let (line, col) = error.line_col(text);
            invalid_errors.insert(
                file.id.clone(),
                format!(
                    "{line}:{col} {}",
                    super::common::parse_error_kind_name(&error.kind)
                ),
            );
        }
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
    super::common::check_error_golden(
        "corpus-errors.txt",
        "# Golden first parse error for every rejected invalid corpus fixture,\n\
         # as `<id>\\t<line>:<col> <kind>`. Regenerate with YAMLITO_BLESS=1.\n",
        &invalid_errors,
    );
    eprintln!(
        "corpus: {} files, {skipped} skipped (not UTF-8)",
        files.len()
    );
    super::common::corpus::check_reasoned_list(
        "corpus-expected-failures.txt",
        HEADER,
        &actual,
        files.len() - skipped,
    );
}
