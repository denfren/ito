mod inputs;

use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use jsonito::{
    LayoutOptions, ParseOptions, Seg, Value, ast, edit, parse, parse_recover, parse_with,
};
use std::hint::black_box;

const SIZES: [usize; 2] = [100, 1000];

fn parsing(c: &mut Criterion) {
    let mut g = c.benchmark_group("parse");
    for n in SIZES {
        for (name, src) in [
            ("flat_object", inputs::flat_object(n)),
            ("flat_array", inputs::flat_array(n)),
            ("nested_arrays", inputs::nested_arrays(n.min(100))),
            ("records", inputs::records(n)),
            ("comments", inputs::comment_block(n)),
            ("long_string", inputs::long_string(n * 10)),
            ("long_number", inputs::long_number(n * 10)),
        ] {
            g.bench_with_input(BenchmarkId::new(name, n), &src, |b, s| {
                b.iter(|| parse(black_box(s)).unwrap())
            });
        }
        let lines = inputs::json_lines(n);
        let opts = ParseOptions::default().with_multiple_documents(true);
        g.bench_with_input(BenchmarkId::new("multi_documents", n), &lines, |b, s| {
            b.iter(|| parse_with(black_box(s), &opts).unwrap())
        });
    }
    g.finish();
}

fn recovery(c: &mut Criterion) {
    let mut g = c.benchmark_group("recover");
    for n in SIZES {
        for (name, src) in [
            ("junk_lines", inputs::junk_lines(n)),
            ("missing_commas", inputs::missing_commas(n)),
            ("unterminated_strings", inputs::unterminated_strings(n)),
            ("unterminated_comments", inputs::unterminated_comments(n)),
        ] {
            g.bench_with_input(BenchmarkId::new(name, n), &src, |b, s| {
                b.iter(|| parse_recover(black_box(s)))
            });
        }
    }
    g.finish();
}

fn emit_decode_build(c: &mut Criterion) {
    let mut g = c.benchmark_group("tree");
    for n in SIZES {
        let src = inputs::records(n);
        let tree = parse(&src).unwrap();
        let value = Value::from_tree(&tree).unwrap();
        g.bench_with_input(BenchmarkId::new("emit", n), &tree, |b, t| {
            b.iter(|| t.emit())
        });
        g.bench_with_input(BenchmarkId::new("decode", n), &tree, |b, t| {
            b.iter(|| Value::from_tree(t).unwrap())
        });
        g.bench_with_input(BenchmarkId::new("to_compact", n), &value, |b, v| {
            b.iter(|| v.to_compact())
        });
        let layout = LayoutOptions::default().with_indent(2);
        g.bench_with_input(BenchmarkId::new("build", n), &value, |b, v| {
            b.iter(|| v.build_with(&layout).unwrap())
        });
        g.bench_with_input(BenchmarkId::new("get_path", n), &tree, |b, t| {
            b.iter(|| ast::get(t, &[Seg::Index(n / 2)]))
        });
    }
    g.finish();
}

fn edits(c: &mut Criterion) {
    let mut g = c.benchmark_group("edit");
    for n in SIZES {
        let tree = parse(&inputs::flat_object(n)).unwrap();
        let key = format!("k{}", n / 2);
        g.bench_with_input(BenchmarkId::new("set", n), &tree, |b, t| {
            b.iter_batched(
                || t.clone(),
                |mut t| edit::set(&mut t, &[Seg::key(&key)], "42", &Default::default()).unwrap(),
                BatchSize::SmallInput,
            )
        });
        g.bench_with_input(BenchmarkId::new("insert_member", n), &tree, |b, t| {
            b.iter_batched(
                || t.clone(),
                |mut t| {
                    edit::insert_member(&mut t, &[], "new", "1", None, &Default::default()).unwrap()
                },
                BatchSize::SmallInput,
            )
        });
        g.bench_with_input(BenchmarkId::new("remove", n), &tree, |b, t| {
            b.iter_batched(
                || t.clone(),
                |mut t| edit::remove(&mut t, &[Seg::key(&key)]).unwrap(),
                BatchSize::SmallInput,
            )
        });
        g.bench_with_input(BenchmarkId::new("sort_members", n), &tree, |b, t| {
            b.iter_batched(
                || t.clone(),
                |mut t| edit::sort_members(&mut t, &[], edit::SortOrder::Ascending).unwrap(),
                BatchSize::SmallInput,
            )
        });
        g.bench_with_input(BenchmarkId::new("set_comment", n), &tree, |b, t| {
            b.iter_batched(
                || t.clone(),
                |mut t| edit::set_leading_comment(&mut t, &[Seg::key(&key)], "c").unwrap(),
                BatchSize::SmallInput,
            )
        });
        g.bench_with_input(BenchmarkId::new("read_comment", n), &tree, |b, t| {
            b.iter(|| ast::leading_comment(t, &[Seg::key(&key)]))
        });
    }
    g.finish();
}

criterion_group!(benches, parsing, recovery, emit_decode_build, edits);
criterion_main!(benches);
