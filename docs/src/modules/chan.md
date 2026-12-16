# `chan` — channels between tasks

Channels for passing values between [`task`](task.md)s: tokio's `mpsc` (many
values over time) and `oneshot` (exactly one). A constructor returns the two
ends as separate handles, a sender and a receiver. Not in `ied`, like `task`;
`if chan then` is the feature test.

| Function | Effect |
| --- | --- |
| `chan.mpsc([capacity])` | new multi-value channel; returns `(sender, receiver)`; bounded when `capacity` is given |
| `chan.oneshot()` | new single-value channel; returns `(sender, receiver)` |

| Sender method | Effect |
| --- | --- |
| `tx:send(value)` | send, waiting for room; `true`, or `false` when closed (async) |
| `tx:try_send(value)` | send without waiting; `true`, or `false, "full"`/`"closed"` |
| `tx:clone()` | another sender on the same `mpsc` channel |
| `tx:close()` | this sender is done |
| `tx:is_closed()` | `true` once no send through `tx` can succeed |

| Receiver method | Effect |
| --- | --- |
| `rx:recv()` | next value, waiting for one; `nil` when closed and drained (async) |
| `rx:try_recv()` | receive without waiting; a value, or `nil, "empty"`/`"closed"` |
| `rx:close()` | the receiver gives up; senders see closed at once |

`tostring(tx)` reads `"chan.sender(mpsc(8))"`, `"chan.sender(mpsc)"`
(unbounded) or `"chan.sender(oneshot)"`; receivers read `"chan.receiver(…)"`.

## Example

```lua
local job_tx, job_rx = chan.mpsc(4)    -- at most 4 queued; send waits beyond that
local res_tx, res_rx = chan.mpsc()

local workers = {}
for id = 1, 3 do
    local out = res_tx:clone()
    workers[#workers + 1] = task.spawn(function()
        while true do
            local job = job_rx:recv()
            if job == nil then break end         -- closed and drained
            out:send({ worker = id, square = job * job })
        end
        out:close()
    end)
end
res_tx:close()                      -- only the workers' clones remain

for n = 1, 10 do job_tx:send(n) end
job_tx:close()                      -- "no more jobs": workers fall out of their loops

for r in function() return res_rx:recv() end do
    print(r.worker, r.square)
end
task.await(workers)
```

## Conventions

**Two questions, two names.** Whether a call *waits* is the method:
`send`/`recv` park the task until they can finish; `try_send`/`try_recv`
return at once, and so can say why they came back empty-handed — `"full"`,
`"empty"` or `"closed"` as a second result. A `"full"`/`"empty"` answer only
makes sense for a call that does not wait, which is why only the `try_`
forms have it.

**A closed channel is never an error.** Both forms answer it as a value:
`false` from a send, `nil` from a receive (the `try_` forms add
`"closed"`). Nothing here raises for a closed channel. Raising is for
misuse: sending `nil`, a bad capacity, cloning a `oneshot` sender.

**Closing.** Each end closes on its own.

- `tx:close()` ends that sender; further sends through it answer `false`. The
  receiver sees closed once **every** sender on the channel is closed — the
  original and each `tx:clone()` — and only after queued values have been
  delivered. A `send` already waiting for room still completes. A sender
  that is garbage-collected counts as closed, but that is as late as the
  collector, so close explicitly.
- `rx:close()` is the receiver giving up: sends answer `false` at once, and a
  `send` parked for room wakes with that answer. Values already queued can
  still be received (drain with `try_recv` to discard them). A `recv` parked
  on an empty channel wakes and answers `nil`.

Both are idempotent. For a `oneshot`, a successful `send` spends the sender,
so a second `send` answers `false`; `tx:close()` before sending means no
value will ever come.

**Nobody closing is a hang.** A `recv` on an empty channel with an open
sender waits for as long as the sender might still send — forever, if its
holder just forgets it. Since tasks are drained before the run ends, that
stalls the run. Have the producing side `close()`.

**`nil` cannot be sent**, since a closed `recv` answers `nil`; `send(nil)`
raises. Send `null` or `false` to mean "nothing". Everything else can be
sent, including tables, functions and handles — by reference, as all tasks
share one Luau state: the receiver gets the *same* table, not a copy.

**Bounded or not.** `chan.mpsc(n)` queues at most `n` values and `send`
waits for room, which is how a fast producer is held to a slow consumer;
`n` must be a positive integer. Without `n` the queue is unbounded and
`send` never waits. A `oneshot` never waits to send.

**Several receivers** may call `recv` on one receiver handle; they take
turns, so an `mpsc` is a work queue. Each value goes to exactly one of them.

**Validation** happens at the call: a bad capacity raises from
`chan.mpsc`, a `nil` value from `send`/`try_send`.

## `chan.mpsc`

A channel for many values, delivered in order.

**Signature:** `chan.mpsc(capacity?: integer) -> (sender, receiver)`

**Parameters:**
- `capacity` — the most values queued at once; a positive integer. Omitted or `nil` means unbounded.

**Returns:** the sender and the receiver.

**Errors:** raises (`chan.mpsc: capacity must be …`) for `0`, a negative or a non-integer capacity.

```lua
local tx, rx = chan.mpsc(2)
print(tx:try_send("a"), tx:try_send("b"))   --> true  true
print(tx:try_send("c"))                      --> false  full
```

## `chan.oneshot`

A channel for exactly one value — typically a reply.

**Signature:** `chan.oneshot() -> (sender, receiver)`

**Returns:** the sender and the receiver. The first `send` delivers; the first `recv` that gets the value ends the channel.

```lua
local reply_tx, reply_rx = chan.oneshot()
task.spawn(function() reply_tx:send(expensive()) end)
local answer = reply_rx:recv()
```

## `tx:send`

Send a value, waiting while a bounded channel is full.

**Signature:** `tx:send(value: any) -> boolean` (async)

**Parameters:** `value` — anything but `nil`.

**Returns:** `true` once queued; `false` if the sender or the channel is closed.

**Errors:** raises on `nil`; never on a closed channel.

```lua
if not tx:send(job) then return end   -- receiver gone
```

## `tx:try_send`

Send without waiting.

**Signature:** `tx:try_send(value: any) -> (boolean, string?)`

**Returns:** `true`; or `false, "full"` when a bounded channel has no room; or `false, "closed"`.

**Errors:** raises on `nil`; never on a full or closed channel.

```lua
local ok, why = tx:try_send(x)   --> false, "full"
```

## `tx:clone`

Another sender on the same `mpsc` channel, for another producer.

**Signature:** `tx:clone() -> sender`

**Returns:** a new sender. It closes on its own; the receiver sees closed when all of them have. Cloning a closed sender gives a closed one.

**Errors:** raises on a `oneshot` sender, which carries exactly one value.

```lua
local other = tx:clone()
```

## `tx:close`

End this sender. See *Closing* above.

**Signature:** `tx:close()`

**Returns:** nothing. Closing twice is fine.

```lua
tx:close()
print(tx:send(1))   --> false
```

## `tx:is_closed`

Whether a send through this sender can still succeed.

**Signature:** `tx:is_closed() -> boolean`

**Returns:** `true` after `tx:close()`, after `rx:close()`, or after a `oneshot` has been sent.

```lua
local tx, rx = chan.mpsc()
print(tx:is_closed())   --> false
rx:close()
print(tx:is_closed())   --> true
```

## `rx:recv`

Wait for the next value.

**Signature:** `rx:recv() -> any` (async)

**Returns:** the value, or `nil` once the channel is closed — every sender closed, or `rx:close()` — and every queued value has been delivered. On a `oneshot`, only the first value; `nil` afterwards.

**Errors:** none.

```lua
for job in function() return rx:recv() end do handle(job) end
```

## `rx:try_recv`

Receive without waiting.

**Signature:** `rx:try_recv() -> (any, string?)`

**Returns:** a value; or `nil, "empty"` when nothing is queued (including while another task is parked in `recv`); or `nil, "closed"`.

**Errors:** none.

```lua
local v, why = rx:try_recv()   --> nil, "empty"
```

## `rx:close`

The receiver gives up. See *Closing* above.

**Signature:** `rx:close()`

**Returns:** nothing. Closing twice is fine.

```lua
rx:close()
print(tx:send(1))   --> false
```
