mod inputs;

use std::hint::black_box;
use std::time::Duration;

use criterion::measurement::WallTime;
use criterion::{BatchSize, BenchmarkGroup, Criterion, Throughput};

use hclito::ast::{ExprTree, Template};
use hclito::{Document, LayoutOptions, Seg, Value, diagnostics, parse, parse_recover};

const BREADTH: usize = 20_000;

const SERVICES: usize = 500;

const DEEP: usize = 20_000;

fn slow(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(4));
    group.warm_up_time(Duration::from_secs(1));
}

fn shapes() -> Vec<(&'static str, String)> {
    vec![
        ("flat_body_20k", inputs::flat_body(BREADTH)),
        ("flat_tuple_20k", inputs::flat_tuple(BREADTH)),
        ("flat_object_20k", inputs::flat_object(BREADTH)),
        ("labelled_blocks_20k", inputs::labelled_blocks(BREADTH)),
        ("repeated_blocks_20k", inputs::repeated_blocks(BREADTH)),
        ("config_500", inputs::config(SERVICES)),
        ("commented_20k", inputs::commented(BREADTH)),
        ("long_string_1m", inputs::long_string(1_000_000)),
        ("heredoc_20k", inputs::heredoc(BREADTH)),
        ("interpolations_20k", inputs::many_interpolations(BREADTH)),
    ]
}

fn bench_parse(c: &mut Criterion) {
    let mut group = c.benchmark_group("parse");
    slow(&mut group);
    for (id, text) in shapes() {
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_function(format!("{id}/strict"), |b| {
            b.iter(|| parse(black_box(&text)).unwrap())
        });
        group.bench_function(format!("{id}/recover"), |b| {
            b.iter(|| parse_recover(black_box(&text)))
        });
    }

    for (id, text) in [
        ("nested_tuple_20k", inputs::nested_tuple(DEEP)),
        ("nested_blocks_20k", inputs::nested_blocks(DEEP)),
        ("binary_chain_20k", inputs::binary_chain(DEEP)),
        ("nested_template_20k", inputs::nested_template(DEEP)),
        ("garbage_20k", inputs::garbage(DEEP)),
    ] {
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_function(format!("{id}/recover"), |b| {
            b.iter(|| parse_recover(black_box(&text)))
        });
    }
    group.finish();
}

fn bench_layers(c: &mut Criterion) {
    let mut group = c.benchmark_group("layers");
    slow(&mut group);
    for (id, text) in shapes() {
        let tree = parse_recover(&text).0;
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_function(format!("{id}/diagnostics"), |b| {
            b.iter(|| diagnostics(black_box(&tree)))
        });
        group.bench_function(format!("{id}/emit"), |b| b.iter(|| black_box(&tree).emit()));
    }
    let tuple = inputs::flat_tuple(BREADTH).split_off(7);
    group.bench_function("flat_tuple_20k/expr", |b| {
        b.iter(|| ExprTree::parse(black_box(&tuple)))
    });
    let string = format!("\"{}\"", "a ${b} c ".repeat(BREADTH));
    group.bench_function("string_20k/template", |b| {
        b.iter(|| Template::parse(black_box(&string), hclito::ast::TemplateKind::Quoted))
    });
    group.finish();
}

fn bench_values(c: &mut Criterion) {
    let mut group = c.benchmark_group("value");
    slow(&mut group);
    for (id, text) in [
        ("flat_body_20k", inputs::flat_body(BREADTH)),
        ("flat_tuple_20k", inputs::flat_tuple(BREADTH)),
        ("labelled_blocks_20k", inputs::labelled_blocks(BREADTH)),
        ("repeated_blocks_20k", inputs::repeated_blocks(BREADTH)),
        ("commented_20k", inputs::commented(BREADTH)),
    ] {
        let tree = parse(&text).unwrap();
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_function(format!("{id}/decode"), |b| {
            b.iter(|| Value::from_tree(black_box(&tree)).unwrap())
        });
        let value = Value::from_tree(&tree).unwrap();
        group.bench_function(format!("{id}/to_hcl_string"), |b| {
            b.iter(|| black_box(&value).to_hcl_string().unwrap())
        });
        group.bench_function(format!("{id}/build"), |b| {
            b.iter(|| black_box(&value).build().unwrap())
        });
    }
    let layout = LayoutOptions::default()
        .with_indent(4)
        .with_align_equals(true);
    let value = Value::parse(&inputs::flat_body(BREADTH)).unwrap();
    group.bench_function("flat_body_20k/to_hcl_string_aligned", |b| {
        b.iter(|| black_box(&value).to_hcl_string_with(&layout).unwrap())
    });
    group.finish();
}

fn bench_edits(c: &mut Criterion) {
    let mut group = c.benchmark_group("edit");
    slow(&mut group);
    let body = Document::parse_recover(&inputs::flat_body(BREADTH));
    let middle = format!("key{}", BREADTH / 2);
    let run = |group: &mut BenchmarkGroup<'_, WallTime>,
               id: &str,
               doc: &Document,
               f: &dyn Fn(&mut Document)| {
        group.bench_function(id, |b| {
            b.iter_batched(
                || doc.clone(),
                |mut d| {
                    f(&mut d);
                    d
                },
                BatchSize::LargeInput,
            )
        });
    };
    run(&mut group, "flat_body_20k/insert_member_end", &body, &|d| {
        d.insert_member(&[], "new", "1", None, &hclito::LayoutOptions::default())
            .unwrap()
    });
    run(
        &mut group,
        "flat_body_20k/insert_member_front",
        &body,
        &|d| {
            d.insert_member(&[], "new", "1", Some(0), &hclito::LayoutOptions::default())
                .unwrap()
        },
    );
    run(&mut group, "flat_body_20k/insert_item_end", &body, &|d| {
        d.insert_item(
            &[],
            "blk {\n  a = 1\n}",
            None,
            &hclito::LayoutOptions::default(),
        )
        .unwrap()
    });
    run(&mut group, "flat_body_20k/set_middle", &body, &|d| {
        d.set(
            &[Seg::key(&middle)],
            "\"x\"",
            &hclito::LayoutOptions::default(),
        )
        .unwrap()
    });
    run(&mut group, "flat_body_20k/remove_middle", &body, &|d| {
        d.remove(&[Seg::key(&middle)]).unwrap()
    });
    run(&mut group, "flat_body_20k/rename_middle", &body, &|d| {
        d.rename_key(&[Seg::key(&middle)], "renamed").unwrap()
    });
    run(
        &mut group,
        "flat_body_20k/move_middle_to_front",
        &body,
        &|d| {
            d.move_member(&[Seg::key(&middle)], 0, &hclito::LayoutOptions::default())
                .unwrap()
        },
    );
    run(
        &mut group,
        "flat_body_20k/set_leading_comment",
        &body,
        &|d| d.set_leading_comment(&[Seg::key(&middle)], "note").unwrap(),
    );
    run(
        &mut group,
        "flat_body_20k/set_trailing_comment",
        &body,
        &|d| {
            d.set_trailing_comment(&[Seg::key(&middle)], "note")
                .unwrap()
        },
    );
    let tuple = Document::parse_recover(&inputs::flat_tuple(BREADTH));
    run(
        &mut group,
        "flat_tuple_20k/insert_element_end",
        &tuple,
        &|d| {
            d.insert_element(
                &[Seg::key("list")],
                "1",
                None,
                &hclito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
    let object = Document::parse_recover(&inputs::flat_object(BREADTH));
    run(
        &mut group,
        "flat_object_20k/insert_member_end",
        &object,
        &|d| {
            d.insert_member(
                &[Seg::key("obj")],
                "new",
                "1",
                None,
                &hclito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
    let blocks = Document::parse_recover(&inputs::labelled_blocks(BREADTH));
    run(
        &mut group,
        "labelled_blocks_20k/set_inside",
        &blocks,
        &|d| {
            d.set(
                &[Seg::key("item"), Seg::key("7"), Seg::key("x")],
                "0",
                &hclito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
    let broken = Document::parse_recover(&inputs::garbage(BREADTH / 4));
    run(
        &mut group,
        "garbage_5k/insert_member_refused",
        &broken,
        &|d| {
            let _ = d.insert_member(&[], "new", "1", None, &hclito::LayoutOptions::default());
        },
    );
    group.finish();
}

fn bench_navigation(c: &mut Criterion) {
    let mut group = c.benchmark_group("navigate");
    slow(&mut group);
    let doc = Document::parse_recover(&inputs::flat_body(BREADTH));
    let last = format!("key{}", BREADTH - 1);
    group.bench_function("flat_body_20k/get_last", |b| {
        b.iter(|| black_box(&doc).get(&[Seg::key(&last)]))
    });
    let value = Value::parse(&inputs::flat_body(BREADTH)).unwrap();
    group.bench_function("flat_body_20k/value_get_last", |b| {
        b.iter(|| black_box(&value).get(&last).unwrap())
    });
    group.finish();
}

fn main() {
    let mut c = Criterion::default().configure_from_args();
    bench_parse(&mut c);
    bench_layers(&mut c);
    bench_values(&mut c);
    bench_edits(&mut c);
    bench_navigation(&mut c);
    c.final_summary();
}
