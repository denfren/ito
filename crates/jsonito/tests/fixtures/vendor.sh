#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fetch() {
    git init -q "$work/$1"
    git -C "$work/$1" fetch -q --depth 1 "$2" "$3"
    git -C "$work/$1" checkout -q FETCH_HEAD
}
fetch jts https://github.com/nst/JSONTestSuite 1ef36fa01286573e846ac449e8683f8833c5b26a
fetch njb https://github.com/miloyip/nativejson-benchmark 478d5727c2a4048e835a29c65adecc7d795360d5
fetch jstest https://github.com/json-schema-org/JSON-Schema-Test-Suite e2a68a15cd490750fd6b95e604e4054d7d978d1f
rm -rf "$here/JSONTestSuite" "$here/nativejson-roundtrip" "$here/JSON-Schema-Test-Suite"
mkdir -p "$here/JSONTestSuite" "$here/nativejson-roundtrip" "$here/JSON-Schema-Test-Suite"
cp "$work/jts/test_parsing/"*.json "$here/JSONTestSuite/"
cp "$work/jts/LICENSE" "$here/JSONTestSuite/LICENSE"
cp "$work/njb/data/roundtrip/"*.json "$here/nativejson-roundtrip/"
cp "$work/njb/LICENSE" "$here/nativejson-roundtrip/LICENSE"
cp -R "$work/jstest/validation/tests" "$here/JSON-Schema-Test-Suite/validation"
cp -R "$work/jstest/annotations/tests" "$here/JSON-Schema-Test-Suite/annotations"
cp "$work/jstest/LICENSE" "$here/JSON-Schema-Test-Suite/LICENSE"
