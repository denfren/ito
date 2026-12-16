mod dotenvito 'crates/dotenvito/Justfile'
mod hclito 'crates/hclito/Justfile'
mod jsonito 'crates/jsonito/Justfile'
mod tomlito 'crates/tomlito/Justfile'
mod yamlito 'crates/yamlito/Justfile'

# Container runtime: $CONTAINER if set, else the first of container (Apple), podman, docker.
container := env("CONTAINER", `for c in container podman docker; do command -v $c >/dev/null 2>&1 && { echo $c; break; }; done; true`)
# SELinux relabelling is a podman/docker flag; Apple's `container` has no such option.
secopt := if container == "container" { "" } else { "--security-opt label=disable" }
img := "ito-test"
platform := env("PLATFORM", "linux/amd64")
root := source_directory()

default:
    @just --list


build:
    cargo build

build-release:
    cargo build --release

check:
    cargo check


# Run the full test suite on the host with cargo.
test *args:
    cargo test --workspace {{args}}

# Run the full suite in the container (baked HCL corpus/Go tooling, ITO_FULL=1).
test-container *args: image
    {{container}} run --rm --platform {{platform}} {{secopt}} \
        -v "{{root}}":/work \
        -v {{img}}-cargo:/cache/cargo -v {{img}}-target:/cache/target \
        {{img}} sh -c 'cargo nextest run --workspace {{args}} && cargo test --workspace --doc'

# Run tests and update all insta snapshots in place.
test-accept:
    INSTA_UPDATE=always cargo test --workspace --no-fail-fast

_check:
    #!/usr/bin/env bash
    if [ -z "{{container}}" ] || ! command -v "{{container}}" >/dev/null 2>&1; then
        echo "error: no container runtime found; install podman or docker (or set CONTAINER=...)" >&2
        exit 1
    fi

# Build the test container image.
image: _check
    {{container}} build --platform {{platform}} -t {{img}} -f {{root}}/Containerfile {{root}}

# Interactive shell in the container.
shell: image
    {{container}} run --rm --platform {{platform}} -it {{secopt}} \
        -v "{{root}}":/work \
        -v {{img}}-cargo:/cache/cargo -v {{img}}-target:/cache/target \
        {{img}} bash


fmt:
    cargo fmt

fmt-check:
    cargo fmt --all --check

clippy:
    cargo clippy --workspace --all-targets --all-features -- -D warnings

ci: fmt-check clippy test


docs:
    mdbook build docs

docs-serve:
    mdbook serve docs

doc topic="":
    cargo run --quiet --bin ito -- --doc {{topic}}


run script *args:
    cargo run --quiet --bin ito -- {{script}} {{args}}

run-ied script *args:
    cargo run --quiet --bin ied -- {{script}} {{args}}


install:
    cargo install --path ito

dist:
    dist build

dist-plan:
    dist plan
