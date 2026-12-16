#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
sha=64ad62785d442eb4d45df3a1764962dafd5bc98b
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
git init -q "$tmp/r"
git -C "$tmp/r" fetch -q --depth 1 https://github.com/tree-sitter-grammars/tree-sitter-hcl "$sha"
git -C "$tmp/r" checkout -q FETCH_HEAD
dest=${1:-$here/../upstream}
mkdir -p "$dest"
cp -R "$tmp/r/example/real_world_stuff" "$dest/tree-sitter-hcl-real-world"
