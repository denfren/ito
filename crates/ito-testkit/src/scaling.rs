use std::time::{Duration, Instant};

pub const BOUND: f64 = 10.0;

pub const ATTEMPTS: usize = 3;

fn timed<T>(f: &mut impl FnMut() -> T) -> Duration {
    let start = Instant::now();
    let result = f();
    let elapsed = start.elapsed();

    drop(result);
    elapsed
}

pub fn assert_linear<S, L>(
    what: &str,
    runs: usize,
    mut small: impl FnMut() -> S,
    mut large: impl FnMut() -> L,
) {
    let mut ratios = Vec::new();
    for _ in 0..ATTEMPTS {
        let (mut best_small, mut best_large) = (Duration::MAX, Duration::MAX);
        for _ in 0..runs {
            best_small = best_small.min(timed(&mut small));
            best_large = best_large.min(timed(&mut large));
        }
        let ratio = best_large.as_secs_f64() / best_small.as_secs_f64().max(1e-9);

        println!("{what}: ratio {ratio:.2} ({best_small:?} -> {best_large:?})");
        if ratio <= BOUND {
            return;
        }
        ratios.push(format!("{ratio:.1} ({best_small:?} -> {best_large:?})"));
    }
    panic!(
        "{what}: four times the input takes more than {BOUND} times as long in each of \
         {ATTEMPTS} measurements: {}. Linear growth is 4, quadratic 16.",
        ratios.join(", ")
    );
}
