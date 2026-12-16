#!/bin/sh
set -eu
TAG="${TAG:-v2.2.0}"
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
git clone --quiet --depth 1 --branch "$TAG" https://github.com/toml-lang/toml-test "$tmp/src"
rm -rf "$here/toml-test"
mkdir "$here/toml-test"
cp -R "$tmp/src/tests/." "$here/toml-test/"
cp "$tmp/src/LICENSE" "$here/toml-test/LICENSE"
echo "vendored toml-test $TAG at $(git -C "$tmp/src" rev-parse HEAD)"
