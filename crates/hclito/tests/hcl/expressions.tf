numbers   = [0, 1, -1, 1.5, 1e3, 2.5E-2, 007]
literals  = [true, false, null]
tuple     = [1, "two", [3], { four = 4 }]
object    = { a = 1, "b c" = 2, (key) = 3, d : 4 }
multiline = {
  a = 1
  b = [
    1,
    2,
  ]
}
arith     = 1 + 2 * 3 - 4 / 5 % 6
logic     = a && b || !c
compare   = a == b && c != d && e < f && g >= h
cond      = x ? y : z
nestedc   = a ? b : c ? d : e
call      = max(1, 2, [3, 4]...)
ns        = provider::fn::name(1)
index     = a.b[0].c["k"].*.d[*].e
legacy    = a.0[1]
paren     = (1 + 2) * 3
forlist   = [for x in xs : upper(x) if x != ""]
forobj    = { for k, v in m : k => v... if v != null }
splat     = xs[*].name
