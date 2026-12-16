plain = <<EOT
line one
  line two
EOT

indented = <<-EOT
    stripped
      keeps relative
    EOT

templated = <<EOT
hello ${name}
%{ if enabled }on%{ else }off%{ endif }
%{ for item in items ~}
- ${item}
%{ endfor ~}
escaped $${not} and %%{not}
EOT

block {
  inner = <<-EOT
    nested ${var.x}
  EOT
}

after = 1
