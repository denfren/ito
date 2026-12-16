# Shared by the crates' Justfiles (`import '../common.just'`). The importing
# Justfile must define `crate := "<package name>"`.

# Container runtime: $CONTAINER if set, else the first of container (Apple), podman, docker.
container := env("CONTAINER", `for c in container podman docker; do command -v $c >/dev/null 2>&1 && { echo $c; break; }; done; true`)
# SELinux relabelling is a podman/docker flag; Apple's `container` has no such option.
secopt := if container == "container" { "" } else { "--security-opt label=disable" }
img := "ito-test"
# The official Arch image is amd64-only (emulated on ARM hosts); override with PLATFORM.
platform := env("PLATFORM", "linux/amd64")
# The workspace root: the container mounts all of it, the crate is one member.
root := source_directory() / ".."

# list recipes
default:
    @just --list

_check:
    #!/usr/bin/env bash
    if [ -z "{{container}}" ] || ! command -v "{{container}}" >/dev/null 2>&1; then
        echo "error: no container runtime found; install podman or docker (or set CONTAINER=...)" >&2
        exit 1
    fi

# build the test container image
image: _check
    {{container}} build --platform {{platform}} -t {{img}} -f {{root}}/Containerfile {{root}}

# run the suite on the host with cargo (no container or nextest needed; optional corpus data is skipped if absent); extra args as one quoted word: `just test '--test conformance'`
test *args:
    cargo test -p {{crate}} {{args}}

# run the whole suite in the container (baked corpus, ITO_FULL=1, nextest then doctests); extra nextest args as one quoted word: `just test-container '--test conformance'`
test-container *args: image
    {{container}} run --rm --platform {{platform}} {{secopt}} \
        -v "{{root}}":/work \
        -v {{img}}-cargo:/cache/cargo -v {{img}}-target:/cache/target \
        {{img}} sh -c 'cargo nextest run -p {{crate}} {{args}} && cargo test -p {{crate}} --doc'

# interactive shell in the container
shell: image
    {{container}} run --rm --platform {{platform}} -it {{secopt}} \
        -v "{{root}}":/work \
        -v {{img}}-cargo:/cache/cargo -v {{img}}-target:/cache/target \
        {{img}} bash

# format the sources
fmt:
    cargo fmt

# fmt --check and clippy with warnings denied (host toolchain)
lint:
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings

# build the API docs, warnings denied
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps
