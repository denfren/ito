mod inputs;

use std::hint::black_box;
use std::time::Duration;

use criterion::measurement::WallTime;
use criterion::{BatchSize, BenchmarkGroup, Criterion, Throughput};

use yamlito::ast::{AstNode, BlockMapping, BlockMappingEntry, Node, Stream};
use yamlito::edit::{self, CollectionStyle, SortOrder, ValuePlacement};
use yamlito::{DecodeOptions, MergeKeys, ParseOptions, SyntaxNode, SyntaxTree, Value, fixers};

const BREADTH: usize = 32_000;

const DEEP: usize = 10_000;

const SERVICES: usize = 200;

#[allow(clippy::field_reassign_with_default)]
fn options(max_depth: usize) -> ParseOptions {
    let mut options = ParseOptions::default();
    options.max_depth = max_depth;
    options
}

fn parse(source: &str) -> SyntaxTree {
    yamlito::parse(source).expect("benchmark input parses")
}

fn root(tree: &SyntaxTree) -> SyntaxNode {
    Stream::cast(tree.root().clone())
        .and_then(|stream| stream.documents().next())
        .and_then(|document| document.root_node())
        .expect("a document with a root")
        .syntax()
        .clone()
}

fn entry(map: &SyntaxNode, index: usize) -> BlockMappingEntry {
    BlockMapping::cast(map.clone())
        .expect("a block mapping")
        .entries()
        .nth(index)
        .expect("entry in range")
}

fn value_of(map: &SyntaxNode, index: usize) -> SyntaxNode {
    entry(map, index).value().expect("a value").syntax().clone()
}

fn slow(group: &mut BenchmarkGroup<'_, WallTime>) {
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(4));
    group.warm_up_time(Duration::from_secs(1));
}

fn bench_parse(c: &mut Criterion) {
    let mut group = c.benchmark_group("parse");
    let case = |group: &mut BenchmarkGroup<'_, WallTime>, name: &str, source: String, depth| {
        let options = options(depth);
        yamlito::parse_with(&source, &options).expect("benchmark input parses");
        group.throughput(Throughput::Bytes(source.len() as u64));
        group.bench_function(name, |b| {
            b.iter(|| yamlito::parse_with(black_box(&source), &options).unwrap())
        });
    };
    let default = ParseOptions::DEFAULT_MAX_DEPTH;
    case(
        &mut group,
        "depth_128_flow",
        inputs::nested_flow(default),
        default,
    );
    case(
        &mut group,
        "depth_128_block_seq",
        inputs::nested_block_seq(default),
        default,
    );
    case(
        &mut group,
        "depth_128_block_map",
        inputs::nested_block_map(default),
        default,
    );
    case(&mut group, "small", inputs::small(), default);
    slow(&mut group);
    case(
        &mut group,
        "breadth_32k",
        inputs::flat_map(BREADTH),
        default,
    );
    case(&mut group, "deep_10k_flow", inputs::nested_flow(DEEP), DEEP);
    case(
        &mut group,
        "deep_10k_block_seq",
        inputs::nested_block_seq(DEEP),
        DEEP,
    );
    case(&mut group, "records_4k", inputs::records(4_000), default);
    case(&mut group, "config", inputs::config(SERVICES), default);
    case(
        &mut group,
        "multi_document_2k",
        inputs::multi_document(2_000),
        default,
    );
    group.finish();
}

fn bench_parse_recover(c: &mut Criterion) {
    let mut group = c.benchmark_group("parse_recover");
    slow(&mut group);

    let broken = inputs::with_errors(9_000, 100);
    let (_, errors) = yamlito::parse_recover(&broken);
    assert_eq!(errors.len(), 90);
    group.throughput(Throughput::Bytes(broken.len() as u64));
    group.bench_function("errors_90_in_9k", |b| {
        b.iter(|| yamlito::parse_recover(black_box(&broken)))
    });

    let clean = inputs::flat_map(9_000);
    group.throughput(Throughput::Bytes(clean.len() as u64));
    group.bench_function("clean_9k", |b| {
        b.iter(|| yamlito::parse_recover(black_box(&clean)))
    });
    group.finish();
}

fn bench_emit(c: &mut Criterion) {
    let mut group = c.benchmark_group("emit");
    slow(&mut group);
    for (name, source) in [
        ("breadth_32k", inputs::flat_map(BREADTH)),
        ("config", inputs::config(SERVICES)),
    ] {
        let tree = parse(&source);
        group.throughput(Throughput::Bytes(source.len() as u64));
        group.bench_function(name, |b| b.iter(|| black_box(&tree).emit()));
    }
    group.finish();
}

fn bench_decode(c: &mut Criterion) {
    let mut group = c.benchmark_group("decode");
    slow(&mut group);

    let breadth = parse(&inputs::flat_map(BREADTH));
    group.bench_function("breadth_32k", |b| {
        b.iter(|| Value::from_tree(black_box(&breadth)).unwrap())
    });
    let records = parse(&inputs::records(4_000));
    group.bench_function("records_4k", |b| {
        b.iter(|| Value::from_tree(black_box(&records)).unwrap())
    });
    let stream = parse(&inputs::multi_document(2_000));
    group.bench_function("multi_document_2k", |b| {
        b.iter(|| Value::from_stream(black_box(&stream)).unwrap())
    });

    let config = parse(&inputs::config(SERVICES));
    let mut expand = DecodeOptions::default();
    expand.merge_keys = MergeKeys::Literal;
    let mut keep = expand.clone();
    keep.expand_aliases = false;
    let mut merge = DecodeOptions::default();
    merge.merge_keys = MergeKeys::On;
    for (name, options) in [
        ("config/aliases_expanded", &expand),
        ("config/aliases_kept", &keep),
        ("config/merge_keys_on", &merge),
    ] {
        group.bench_function(name, |b| {
            b.iter(|| Value::from_tree_with(black_box(&config), options).unwrap())
        });
    }
    group.finish();
}

fn bench_build(c: &mut Criterion) {
    let mut group = c.benchmark_group("build");
    slow(&mut group);
    let breadth = Value::from_tree(&parse(&inputs::flat_map(BREADTH))).unwrap();
    group.bench_function("breadth_32k/to_yaml_string", |b| {
        b.iter(|| black_box(&breadth).to_yaml_string().unwrap())
    });
    let records = Value::from_tree(&parse(&inputs::records(4_000))).unwrap();
    group.bench_function("records_4k/to_yaml_string", |b| {
        b.iter(|| black_box(&records).to_yaml_string().unwrap())
    });

    let mut keep = DecodeOptions::default();
    keep.merge_keys = MergeKeys::Literal;
    keep.expand_aliases = false;
    let config = Value::from_tree_with(&parse(&inputs::config(SERVICES)), &keep).unwrap();
    group.bench_function("config/to_yaml_string", |b| {
        b.iter(|| black_box(&config).to_yaml_string().unwrap())
    });

    group.bench_function("config/build", |b| {
        b.iter(|| black_box(&config).build().unwrap())
    });
    group.finish();
}

fn edit_case<T>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    name: &str,
    tree: &SyntaxTree,
    mut routine: impl FnMut(&mut SyntaxTree, &SyntaxNode) -> T,
) {
    {
        let mut tree = tree.clone();
        let root = root(&tree);
        routine(&mut tree, &root);
    }
    group.bench_function(name, |b| {
        b.iter_batched(
            || {
                let tree = tree.clone();
                let root = root(&tree);
                (tree, root)
            },
            |(mut tree, root)| {
                let result = routine(&mut tree, &root);
                (tree, result)
            },
            BatchSize::LargeInput,
        )
    });
}

fn map_edits(
    group: &mut BenchmarkGroup<'_, WallTime>,
    prefix: &str,
    tree: &SyntaxTree,
    len: usize,
) {
    let mid = len / 2;
    let new = || Value::from("inserted");
    edit_case(
        group,
        &format!("{prefix}/insert_map_entry_first"),
        tree,
        |t, map| {
            edit::node::insert_member(t, map, 0, "new", &new(), &yamlito::LayoutOptions::default())
                .unwrap()
        },
    );
    edit_case(
        group,
        &format!("{prefix}/insert_map_entry_middle"),
        tree,
        |t, map| {
            edit::node::insert_member(
                t,
                map,
                mid,
                "new",
                &new(),
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
    edit_case(
        group,
        &format!("{prefix}/insert_map_entry_end"),
        tree,
        |t, map| {
            edit::node::insert_member(
                t,
                map,
                len,
                "new",
                &new(),
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
    edit_case(group, &format!("{prefix}/remove_member"), tree, |t, map| {
        edit::node::remove_member(t, map, mid).unwrap()
    });
    edit_case(group, &format!("{prefix}/replace_value"), tree, |t, map| {
        edit::node::replace_value(
            t,
            &value_of(map, mid),
            &new(),
            &yamlito::LayoutOptions::default(),
        )
        .unwrap()
    });
    let key = Node::cast(entry(&root(tree), mid).key().unwrap().syntax().clone()).unwrap();
    let key = Value::from_node(&key).unwrap();
    edit_case(group, &format!("{prefix}/rename_key"), tree, |t, map| {
        edit::node::rename_key(t, map, &key, "renamed").unwrap()
    });
    edit_case(group, &format!("{prefix}/move_entry"), tree, |t, map| {
        edit::node::move_entry(t, map, 0, len - 1).unwrap()
    });

    edit_case(group, &format!("{prefix}/sort_members"), tree, |t, map| {
        edit::node::sort_members(t, map, SortOrder::Descending).unwrap()
    });
    edit_case(
        group,
        &format!("{prefix}/set_trailing_comment"),
        tree,
        |t, map| {
            entry(map, mid)
                .set_trailing_comment(t, "a comment")
                .unwrap()
        },
    );
    edit_case(
        group,
        &format!("{prefix}/set_leading_comment"),
        tree,
        |t, map| entry(map, mid).set_leading_comment(t, "a comment").unwrap(),
    );
    let mut commented = tree.clone();
    entry(&root(&commented), mid)
        .set_trailing_comment(&mut commented, "a comment")
        .unwrap();
    edit_case(
        group,
        &format!("{prefix}/clear_trailing_comment"),
        &commented,
        |t, map| entry(map, mid).remove_trailing_comment(t).unwrap(),
    );
    edit_case(
        group,
        &format!("{prefix}/set_value_placement_next"),
        tree,
        |t, map| {
            edit::node::set_value_placement(
                t,
                entry(map, mid).syntax(),
                ValuePlacement::NextLine,
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
    let mut below = tree.clone();
    let moved = entry(&root(&below), mid).syntax().clone();
    edit::node::set_value_placement(
        &mut below,
        &moved,
        ValuePlacement::NextLine,
        &yamlito::LayoutOptions::default(),
    )
    .unwrap();
    edit_case(
        group,
        &format!("{prefix}/set_value_placement_same"),
        &below,
        |t, map| {
            edit::node::set_value_placement(
                t,
                entry(map, mid).syntax(),
                ValuePlacement::SameLine,
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
}

fn transfer_edits(group: &mut BenchmarkGroup<'_, WallTime>, prefix: &str, len: usize) {
    let tree = parse(&inputs::flat_map_with_inner(len));
    let mid = len / 2;
    edit_case(
        group,
        &format!("{prefix}/move_entry_to_out"),
        &tree,
        |t, map| {
            edit::node::move_entry_to(
                t,
                map,
                mid,
                &value_of(map, len),
                1,
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );

    edit_case(
        group,
        &format!("{prefix}/move_entry_to_in"),
        &tree,
        |t, map| {
            edit::node::move_entry_to(
                t,
                &value_of(map, len),
                0,
                map,
                mid,
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
}

fn bench_edit(c: &mut Criterion) {
    let mut group = c.benchmark_group("edit");

    let small = parse(&inputs::flat_map(8));
    map_edits(&mut group, "small", &small, 8);
    let small = parse(&inputs::small());
    edit_case(
        &mut group,
        "small/set_collection_style_flow",
        &small,
        |t, map| {
            edit::node::set_collection_style(
                t,
                &value_of(map, 4),
                CollectionStyle::Flow,
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
    edit_case(
        &mut group,
        "small/set_collection_style_block",
        &small,
        |t, map| {
            edit::node::set_collection_style(
                t,
                &value_of(map, 3),
                CollectionStyle::Block,
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );

    transfer_edits(&mut group, "small", 8);
    let two = parse(&inputs::multi_document(2));
    edit_case(&mut group, "small/move_document", &two, |t, _| {
        edit::move_document(t, 0, 1).unwrap()
    });

    slow(&mut group);
    let breadth = parse(&inputs::flat_map(BREADTH));
    map_edits(&mut group, "breadth_32k", &breadth, BREADTH);
    transfer_edits(&mut group, "breadth_32k", BREADTH);
    let stream = parse(&inputs::multi_document(2_000));
    edit_case(
        &mut group,
        "multi_document_2k/move_document",
        &stream,
        |t, _| edit::move_document(t, 0, 1_999).unwrap(),
    );

    let nested = parse(&inputs::nested_collection(1_000));
    edit_case(
        &mut group,
        "nested_1k/set_collection_style_flow",
        &nested,
        |t, map| {
            edit::node::set_collection_style(
                t,
                &value_of(map, 1),
                CollectionStyle::Flow,
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
    let mut flow = nested.clone();
    let items = value_of(&root(&flow), 1);
    edit::node::set_collection_style(
        &mut flow,
        &items,
        CollectionStyle::Flow,
        &yamlito::LayoutOptions::default(),
    )
    .unwrap();
    edit_case(
        &mut group,
        "nested_1k/set_collection_style_block",
        &flow,
        |t, map| {
            edit::node::set_collection_style(
                t,
                &value_of(map, 1),
                CollectionStyle::Block,
                &yamlito::LayoutOptions::default(),
            )
            .unwrap()
        },
    );
    group.finish();
}

fn bench_fixers(c: &mut Criterion) {
    let mut group = c.benchmark_group("fixers");
    slow(&mut group);
    let config = parse(&inputs::config(SERVICES));
    type Fixer = fn(&mut SyntaxTree) -> fixers::FixReport;
    let all: [(&str, Fixer); 9] = [
        ("yaml11_bool_to_yaml12", fixers::yaml11_bool_to_yaml12),
        ("yaml11_octal_to_quoted", fixers::yaml11_octal_to_quoted),
        (
            "yaml11_sexagesimal_to_quoted",
            fixers::yaml11_sexagesimal_to_quoted,
        ),
        ("yaml11_bool_to_quoted", fixers::yaml11_bool_to_quoted),
        ("yaml11_hazards_to_quoted", fixers::yaml11_hazards_to_quoted),
        ("trim_trailing_whitespace", fixers::trim_trailing_whitespace),
        ("reindent", fixers::reindent),
        ("unquote_scalars", fixers::unquote_scalars),
        ("prefer_single_quotes", fixers::prefer_single_quotes),
    ];
    for (name, fixer) in all {
        edit_case(&mut group, &format!("config/{name}"), &config, |t, _| {
            fixer(t)
        });
    }
    group.finish();
}

fn main() {
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(|| {
            let mut criterion = Criterion::default().configure_from_args();
            bench_parse(&mut criterion);
            bench_parse_recover(&mut criterion);
            bench_emit(&mut criterion);
            bench_decode(&mut criterion);
            bench_build(&mut criterion);
            bench_edit(&mut criterion);
            bench_fixers(&mut criterion);
            criterion.final_summary();
        })
        .expect("spawn the benchmark thread")
        .join()
        .expect("benchmarks ran");
}
