# Provider configuration
terraform {
  required_version = ">= 1.5.0" // trailing comment

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 5.0"
    }
  }
}

/* A block
   comment */
provider "aws" {
  region = var.region # inline
}

variable "tags" {
  type    = map(string)
  default = {
    Name        = "web"
    "quoted-key" = "x"
    env: "prod"
  }
}

locals {
  names   = [for s in var.servers : upper(s.name) if s.enabled]
  by_name = {for s in var.servers : s.name => s... if s.enabled}
  first   = var.servers[0].name
  legacy  = var.list.0.id
  all_ids = aws_instance.web[*].id
  also    = var.servers.*.name
  cond    = var.a > 1 && !var.b || var.c == "x" ? "yes" : "no"
  math    = -1 + 2 * (3 - 4) / 5 % 2
  nested  = [
    1,
    2.5,
    1e10,
    [true, false, null],
  ]
  fn      = merge(local.a, local.b, [1, 2]...)
  ns      = provider::aws::arn_parse("arn:aws:s3:::x")
  tpl     = "Hello, ${var.name}! ${upper("x")} $${literal} %%{literal}"
  direct  = "%{ if var.a }yes%{ else }no%{ endif }"
  strip   = "a ${~ var.x ~} b"
  esc     = "tab\there \"quoted\" é \U0001F600 back\\slash"
  multi   = "${
    var.a
  }"
}

resource "aws_instance" "web" {
  ami = "ami-123"
  user_data = <<-EOT
    #!/bin/bash
    echo "${var.name}"
      indented
  EOT
  raw = <<EOT
no strip
  here
EOT

  ebs_block_device { device_name = "/dev/sda1" }
  empty {}

  lifecycle {
    ignore_changes = [tags]
  }
}

output "x" { value = 1 }
