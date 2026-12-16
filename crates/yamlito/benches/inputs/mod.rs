#![allow(dead_code)]

use std::fmt::Write as _;

pub fn flat_map(n: usize) -> String {
    let mut out = String::with_capacity(n * 22);
    for i in 0..n {
        writeln!(out, "key{i}: value{i}").unwrap();
    }
    out
}

pub fn flat_seq(n: usize) -> String {
    let mut out = String::with_capacity(n * 10);
    for i in 0..n {
        writeln!(out, "- item{i}").unwrap();
    }
    out
}

pub fn nested_flow(n: usize) -> String {
    let mut out = "[".repeat(n);
    out.push_str(&"]".repeat(n));
    out.push('\n');
    out
}

pub fn nested_block_seq(n: usize) -> String {
    let mut out = "- ".repeat(n);
    out.push_str("a\n");
    out
}

pub fn nested_block_map(n: usize) -> String {
    let mut out = String::new();
    for depth in 0..n {
        for _ in 0..depth {
            out.push(' ');
        }
        out.push_str("k:\n");
    }
    for _ in 0..n {
        out.push(' ');
    }
    out.push_str("v\n");
    out
}

pub fn records(n: usize) -> String {
    const RECORD: &str = "\
- name: item
  enabled: true
  limits:
    cpu: 2
    memory: 512
  tags: [a, b]
";
    RECORD.repeat(n)
}

pub fn multi_document(n: usize) -> String {
    let mut out = String::new();
    for i in 0..n {
        writeln!(
            out,
            "---\nkind: ConfigMap\nmetadata:\n  name: cm-{i}\n  labels: {{app: demo}}\ndata:\n  key: value-{i}"
        )
        .unwrap();
    }
    out
}

pub fn config(services: usize) -> String {
    let mut out = String::from(
        "\
# Deployment configuration (generated).
version: 3
project: \"demo\"

defaults: &defaults
  restart: always
  retries: 3
  timeout: 30s
  labels: {team: platform, tier: \"backend\"}

limits: &limits
  cpu: 0.5
  memory: 512M

services:
",
    );
    for i in 0..services {
        let port = 8000 + i;
        write!(
            out,
            "\
  # Service {i}.
  svc-{i}:
    <<: *defaults
    image: \"registry.example.com/app/svc-{i}:1.{i}.0\"  # pinned
    command: [\"serve\", \"--port\", \"{port}\"]
    enabled: yes
    mode: 0755
    environment:
      - LOG_LEVEL=info
      - 'GREETING=hello world'
      - PORT={port}
    ports:
      - {port}
      - \"{port}:80\"
    limits: *limits
    healthcheck:
      test: 'curl -f http://localhost:{port}/health'
      interval: 10s
      retries: 3
    script: |
      set -eu
      echo \"starting svc-{i}\"
      exec serve --port {port}
    description: >-
      Service number {i} of the generated
      configuration document.

"
        )
        .unwrap();
    }
    out.push_str("volumes:\n  data: {}\n  cache: {}\n");
    out
}

pub fn with_errors(n: usize, every: usize) -> String {
    let mut out = String::new();
    for i in 0..n {
        if i % every == every - 1 {
            writeln!(out, "key{i}: - a").unwrap();
        } else {
            writeln!(out, "key{i}: value{i}").unwrap();
        }
    }
    out
}

pub fn small() -> String {
    "\
# A small document.
name: demo
version: 1.2.3
enabled: true
tags: [a, b, c]
server:
  host: localhost
  port: 8080
paths:
  - /usr/bin
  - /usr/local/bin
"
    .to_string()
}

pub fn nested_collection(n: usize) -> String {
    let mut out = String::from("name: demo\nitems:\n");
    for i in 0..n {
        writeln!(out, "  key{i}: value{i}").unwrap();
    }
    out.push_str("after: 1\n");
    out
}

pub fn flat_map_with_inner(n: usize) -> String {
    let mut out = flat_map(n);
    out.push_str("inner:\n  a: 1\n  b: 2\n");
    out
}
