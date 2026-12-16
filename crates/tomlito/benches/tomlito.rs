#[path = "inputs.rs"]
mod inputs;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use tomlito::edit;
use tomlito::{Seg, Value, parse, parse_recover};

fn parsing(c: &mut Criterion) {
    let mut g = c.benchmark_group("parse");
    for (name, src) in [
        ("breadth", inputs::breadth(2_000)),
        ("sections", inputs::sections(1_000)),
        ("array_of_tables", inputs::array_of_tables(1_000)),
        ("long_array", inputs::long_array(5_000)),
        ("inline_table", inputs::inline_table(1_000)),
        ("comments", inputs::comments(2_000)),
        ("deep_arrays", inputs::deep_arrays(60)),
        ("config", inputs::config(500)),
    ] {
        g.bench_with_input(BenchmarkId::from_parameter(name), &src, |b, s| {
            b.iter(|| parse(black_box(s)).unwrap())
        });
    }
    let broken = format!("{}k = \n", inputs::breadth(2_000));
    g.bench_function("recover_with_error", |b| {
        b.iter(|| parse_recover(black_box(&broken)))
    });
    g.finish();
}

fn decoding(c: &mut Criterion) {
    let src = inputs::config(500);
    let tree = parse(&src).unwrap();
    let mut g = c.benchmark_group("value");
    g.bench_function("from_tree", |b| {
        b.iter(|| Value::from_tree(black_box(&tree)).unwrap())
    });
    let value = Value::from_tree(&tree).unwrap();
    g.bench_function("to_toml_string", |b| {
        b.iter(|| black_box(&value).to_toml_string().unwrap())
    });
    g.finish();
}

fn editing(c: &mut Criterion) {
    let src = inputs::config(500);
    let tree = parse(&src).unwrap();
    let mut g = c.benchmark_group("edit");
    g.bench_function("set_existing", |b| {
        b.iter_batched(
            || tree.clone(),
            |mut t| edit::set(&mut t, &[Seg::key("name")], "\"x\"", &Default::default()).ok(),
            criterion::BatchSize::SmallInput,
        )
    });
    g.bench_function("insert_new_key", |b| {
        b.iter_batched(
            || tree.clone(),
            |mut t| edit::set(&mut t, &[Seg::key("zz_new_key")], "1", &Default::default()).unwrap(),
            criterion::BatchSize::SmallInput,
        )
    });
    g.bench_function("remove_missing", |b| {
        b.iter_batched(
            || tree.clone(),
            |mut t| edit::remove(&mut t, &[Seg::key("no_such_key")]).ok(),
            criterion::BatchSize::SmallInput,
        )
    });
    g.finish();
}

criterion_group!(benches, parsing, decoding, editing);
criterion_main!(benches);
