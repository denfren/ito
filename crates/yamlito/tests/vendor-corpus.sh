#!/usr/bin/env bash
set -euo pipefail
[ $# -eq 1 ] && [ -d "$1" ] || { echo "Usage: $0 <checkouts-dir>" >&2; exit 1; }
SRC="$(cd "$1" && pwd)"
OUT="$(cd "$(dirname "$0")" && pwd)/corpus"
vendor() {
    local name=$1 repo=$2 license=$3 root=$4; shift 4
    rm -rf "${OUT:?}/$name"; mkdir -p "$OUT/$name"
    ( cd "$SRC/$repo/$root" && find . -type f "$@" -print0 | sort -z | cpio -0pdm --quiet "$OUT/$name" )
    cp "$SRC/$repo/$license" "$OUT/$name/LICENSE"
    git -C "$SRC/$repo" rev-parse HEAD > "$OUT/$name/REVISION"
    echo "$name: $(find "$OUT/$name" -type f -not -name LICENSE -not -name REVISION | wc -l | tr -d ' ') files @ $(cat "$OUT/$name/REVISION")"
}
vendor schemastore schemastore LICENSE src \( -path './test/*' -o -path './negative_test/*' \) \( -name '*.yml' -o -name '*.yaml' \)
vendor pyyaml pyyaml LICENSE tests/legacy_tests/data \( -name '*.data' -o -name '*.loader-error' -o -name '*.single-loader-error' -o -name '*.canonical' \)
vendor libyaml libyaml LICENSE . \( -path './examples/*' -o -path './regression-inputs/*' \) \( -name '*.yml' -o -name '*.yaml' \)
vendor js-yaml js-yaml LICENSE benchmark/samples -name '*.yaml'
vendor eemeli-yaml yaml LICENSE tests/artifacts \( -name '*.yml' -o -name '*.yaml' \)
vendor openapi OpenAPI-Specification LICENSE . \( -path './_archive_/schemas/*' -o -path './proposals/*' \) \( -name '*.yml' -o -name '*.yaml' \)
