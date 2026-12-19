#!/usr/bin/env bash
set -euo pipefail
if [ $# -ne 1 ] || [ ! -d "$1" ]; then
    echo "Usage: $0 <path-to-yaml-test-suite-data-checkout>" >&2
    exit 1
fi
SRC="$(cd "$1" && pwd)"
OUT="$(cd "$(dirname "$0")" && pwd)/yaml-test-suite"
LICENSE_TMP="$(mktemp)"
cp "$OUT/LICENSE" "$LICENSE_TMP"
rm -rf "$OUT"
mkdir -p "$OUT"
count=0
while IFS= read -r input; do
    dir="$(dirname "$input")"
    rel="${dir#"$SRC"/}"
    mkdir -p "$OUT/$rel"
    for f in in.yaml in.json test.event error ===; do
        if [ -e "$dir/$f" ]; then
            cp "$dir/$f" "$OUT/$rel/$f"
        fi
    done
    count=$((count + 1))
done < <(find "$SRC" -name in.yaml -not -path "$SRC/.git/*" -not -path "$SRC/name/*" -not -path "$SRC/tags/*" | sort)
git -C "$SRC" rev-parse HEAD > "$OUT/REVISION"
mv "$LICENSE_TMP" "$OUT/LICENSE"
echo "Vendored $count cases at $(cat "$OUT/REVISION")"
