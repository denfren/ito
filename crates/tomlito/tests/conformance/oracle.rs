use super::common::*;

#[test]
fn oracle_agrees_with_corpus() {
    run_corpus("oracle", oracle_decode);
}

#[test]
fn differential_accept_reject() {
    use std::collections::BTreeSet;
    let mut diff = BTreeSet::new();
    let mut checked = 0;
    for c in cases() {
        checked += 1;
        let (a, b) = (tomlito_decode(&c.toml), oracle_decode(&c.toml));
        let same = match (&a, &b) {
            (Outcome::Unimplemented, _) => continue,
            (Outcome::Accepted(x), Outcome::Accepted(y)) => normalize(x) == normalize(y),
            (Outcome::Rejected(_), Outcome::Rejected(_)) => true,
            _ => false,
        };
        if !same {
            diff.insert(c.id);
        }
    }
    check_known_failures(
        "differential",
        "# tomlito vs `toml` crate disagreements (accept/reject or decoded value).\n# Regenerate: TOMLITO_BLESS=1 cargo test --test conformance\n",
        &diff,
        checked,
        681,
    );
}
