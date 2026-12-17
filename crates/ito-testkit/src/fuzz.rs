use crate::report::{Report, catch};
use crate::rng::Random;

pub fn env_iters(var: &str, default: usize) -> usize {
    std::env::var(var)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

pub fn run_mutations<R: Random>(
    rng: &mut R,
    corpus: &[String],
    iters: usize,
    mutate: impl Fn(&mut R, &str) -> String,
    check: impl Fn(&str) -> Option<String>,
) {
    let mut report = Report::default();
    for _ in 0..iters {
        let base = rng.below(corpus.len());
        let input = mutate(rng, &corpus[base]);
        report.checked();
        match catch(|| check(&input)) {
            Ok(None) => {}
            Ok(Some(category)) => report.fail(category, format!("{input:?}")),
            Err(panic) => {
                let panic: String = panic.chars().take(120).collect();
                report.fail(format!("panic: {panic}"), format!("{input:?}"));
            }
        }
    }
    report.finish();
}
