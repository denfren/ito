empty {}
one_line { a = 1 }
labelled "x" "y" {
  a = 1
}
quoted_label "has space" {
}
repeated {
  id = 1
}
repeated {
  id = 2
}
outer {
  middle {
    inner {
      deep = true
    }
  }
}
semi { a = 1 }
