#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fetch() {
  git init -q "$tmp/$1"
  git -C "$tmp/$1" fetch -q --depth 1 "$2" "$3"
  git -C "$tmp/$1" checkout -q FETCH_HEAD
}
HCL=00057cf06d7b38a3f89e6e54d622eee98322b314
HCLRS=53778aee0c13b878c1a7701fef9e579bbdde1906
TS=64ad62785d442eb4d45df3a1764962dafd5bc98b
PY=ac094f74d1d8cb11e8b7d0ef94a934251d791bd6
fetch hcl https://github.com/hashicorp/hcl "$HCL"
fetch hcl-rs https://github.com/martinohmann/hcl-rs "$HCLRS"
fetch ts https://github.com/tree-sitter-grammars/tree-sitter-hcl "$TS"
fetch py https://github.com/amplify-education/python-hcl2 "$PY"
rm -rf "$here/hashicorp-hcl" "$here/hcl-rs" "$here/tree-sitter-hcl" "$here/python-hcl2"
mkdir -p "$here/hashicorp-hcl" "$here/hcl-rs" "$here/tree-sitter-hcl" "$here/python-hcl2"
cp "$tmp/hcl/LICENSE" "$here/hashicorp-hcl/LICENSE"
cp -R "$tmp/hcl/specsuite/tests" "$here/hashicorp-hcl/specsuite"
mkdir -p "$here/hashicorp-hcl/fuzz-hclsyntax" "$here/hashicorp-hcl/fuzz-hclwrite"
cp "$tmp"/hcl/hclsyntax/fuzz/testdata/fuzz/FuzzParseConfig/* "$here/hashicorp-hcl/fuzz-hclsyntax/"
cp "$tmp"/hcl/hclwrite/fuzz/testdata/fuzz/FuzzParseConfig/* "$here/hashicorp-hcl/fuzz-hclwrite/"
cp "$tmp/hcl-rs/LICENSE-MIT" "$tmp/hcl-rs/LICENSE-APACHE" "$here/hcl-rs/"
cp -R "$tmp/hcl-rs/crates/specsuite/tests" "$here/hcl-rs/specsuite"
mkdir -p "$here/hcl-rs/testdata"
cp "$tmp"/hcl-rs/crates/testdata/data/* "$here/hcl-rs/testdata/"
cp "$tmp/ts/LICENSE" "$here/tree-sitter-hcl/LICENSE"
mkdir -p "$here/tree-sitter-hcl/corpus"
cp "$tmp"/ts/test/corpus/*.txt "$here/tree-sitter-hcl/corpus/"
cp "$tmp/py/LICENSE" "$here/python-hcl2/LICENSE"
mkdir -p "$here/python-hcl2/hcl2_original" "$here/python-hcl2/specialized"
cp "$tmp"/py/test/integration/hcl2_original/*.tf "$here/python-hcl2/hcl2_original/"
cp "$tmp"/py/test/integration/specialized/*.tf "$here/python-hcl2/specialized/"
