#[test]
fn conformance() {
    super::common::run_corpus("conformance", super::common::tomlito_decode);
}
