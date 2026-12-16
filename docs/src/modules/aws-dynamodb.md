# `aws.dynamodb` — AWS DynamoDB

Tables, TTL, single-item reads and writes, queries and scans, batches and
transactions, with items as plain Luau tables (no `{S = ...}` wrappers). Like
the other `aws` services it is `ito` only — it is ambient network access, so
nothing is registered under `ied`.

| Function | Effect |
| --- | --- |
| `aws.dynamodb.describe_table(name)` | describe one table: status, keys, billing, indexes |
| `aws.dynamodb.list_tables()` | list table names (every page) |
| `aws.dynamodb.create_table(name)` | create a table with keys, billing and indexes |
| `aws.dynamodb.delete_table(name)` | delete a table |
| `aws.dynamodb.update_ttl(table, attribute)` | enable TTL on `attribute` |
| `aws.dynamodb.disable_ttl(table)` | disable TTL (a no-op when it is already off) |
| `aws.dynamodb.describe_ttl(table)` | read a table's TTL setting |
| `aws.dynamodb.get_item(table, key)` | read one item by primary key |
| `aws.dynamodb.put_item(table, item)` | write (replace) one item |
| `aws.dynamodb.update_item(table, key)` | change attributes of one item in place |
| `aws.dynamodb.delete_item(table, key)` | delete one item |
| `aws.dynamodb.query(table)` | read the items under one partition key (every page) |
| `aws.dynamodb.scan(table)` | read a whole table or index (every page) |
| `aws.dynamodb.batch_get(table, keys)` | read many items from one table |
| `aws.dynamodb.batch_write(table)` | put and delete many items in one table |
| `aws.dynamodb.transact_get()` | read items across tables, consistently |
| `aws.dynamodb.transact_write()` | write items across tables, all or nothing |
| `aws.dynamodb.set(members)` | build a DynamoDB set (`SS`/`NS`/`BS`) |
| `aws.dynamodb.binary(bytes)` | wrap raw bytes as a binary (`B`) value |

Builder methods, by constructor (each is documented in the constructor's
section):

| Builder | Methods |
| --- | --- |
| `describe_table`, `describe_ttl`, `update_ttl`, `disable_ttl` | `:send()` |
| `list_tables` | `:prefix(p)`, `:max_items(n)`, `:send()` |
| `create_table` | `:hash_key(name, type)`, `:range_key(name, type)`, `:on_demand()`, `:provisioned(read, write)`, `:gsi(name, spec)`, `:lsi(name, spec)`, `:wait([timeout])`, `:send()` |
| `delete_table` | `:wait([timeout])`, `:send()` |
| `get_item` | `:names(t)`, `:projection(p)`, `:consistent([on])`, `:big_numbers(mode)`, `:return_capacity([level])`, `:send()` |
| `put_item` | `:names(t)`, `:values(t)`, `:condition(expr[, values])`, `:return_old([on])`, `:big_numbers(mode)`, `:return_capacity([level])`, `:send()` |
| `delete_item` | as `put_item` |
| `update_item` | `:names(t)`, `:values(t)`, `:condition(expr[, values])`, `:set(...)`, `:remove(...)`, `:add(path, value)`, `:delete(path, set)`, `:returning(what)`, `:big_numbers(mode)`, `:return_capacity([level])`, `:send()` |
| `query` | `:key_condition(expr[, values])`, `:filter(expr[, values])`, `:names(t)`, `:values(t)`, `:index(name)`, `:projection(...)`, `:consistent()`, `:descending()`, `:page_size(n)`, `:max_items(n)`, `:all()`, `:start_key(key)`, `:big_numbers(mode)`, `:return_capacity()`, `:send()` |
| `scan` | as `query` without `:key_condition`/`:descending`, plus `:segment(i, n)` |
| `batch_get` | `:consistent()`, `:projection(p)`, `:names(t)`, `:big_numbers(mode)`, `:return_capacity()`, `:send()` |
| `batch_write` | `:put(item)`, `:delete(key)`, `:put_all(items)`, `:delete_all(keys)`, `:return_capacity()`, `:send()` |
| `transact_get` | `:get(table, key[, opts])`, `:big_numbers(mode)`, `:return_capacity()`, `:send()` |
| `transact_write` | `:put(...)`, `:update(...)`, `:delete(...)`, `:check(...)`, `:token(t)`, `:return_capacity()`, `:send()` |

## Example

```lua
local r = aws.dynamodb.put_item("users", { id = "u1", name = "Ada", logins = 0 })
    :condition("attribute_not_exists(id)")
    :send()
if not r.ok then print(r.code) end            --> "ConditionalCheckFailed" if u1 exists

local _, user = aws.dynamodb.update_item("users", { id = "u1" })
    :add("logins", 1)
    :set("last_login", time.format_rfc3339_utc(time.now()))
    :returning("ALL_NEW")
    :send()
print(user.logins)                             --> 1

local env, orders = aws.dynamodb.query("orders")
    :key_condition("customer = :c and placed > :t", { [":c"] = "u1", [":t"] = 1700000000 })
    :descending()
    :max_items(50)        -- or :all(): a query reads everything it matches
    :send()
print(env.count, env.last_key)                 -- last_key is set when the cap cut the walk short
```

## Conventions

**Constructor → chain → terminal.** Every operation is a constructor taking
its required arguments (`aws.dynamodb.get_item(table, key)`,
`aws.dynamodb.create_table(name)`, `aws.dynamodb.transact_write()`) that
returns a builder; every configuration method returns that builder so calls
chain; the terminal is always `:send()`. There is no `with_*` here: the
setters are plain verbs (`:condition`, `:consistent`, `:wait`). The
constructors are themselves async calls (they resolve the AWS client), which
is invisible in a script.

**Mutable builders.** Every setter changes the shared builder in place and
returns the same handle, so an alias observes later calls; no setter returns
a copy. Setters differ in whether a repeat call *accumulates* or *replaces*
(see Aliasing, below).

**Method index.** Each constructor's section lists every setter and the
terminal, and a method only exists on the builders it means something for —
`:consistent` is not on `put_item`, `:key_condition` is not on `scan`, `:set`
is only on `update_item`, `:segment` only on `scan`. A misplaced call is
Luau's usual "no such method" error.

**When validation happens.** In three stages:

1. *At the constructor call:* the table name (3–255 characters of letters,
   digits, `_`, `.`, `-`), required string arguments, and the key or item
   table, which is converted to attribute values immediately — a `nil`, a
   function or a cyclic table raises here, naming the attribute path. Empty
   key lists and empty keys raise.
2. *At the setter:* every argument is checked and converted when it is passed
   (an expression-placeholder map, a count, a projection, an index
   spec, a transaction action). Messages are prefixed
   `dynamodb.<op>:<setter>: `.
3. *At `:send()`, before any request:* what only makes sense as a whole — a
   `create_table` without a key or billing mode, an `update_item` with no
   clauses, a `query` without `:key_condition`, a `query` or `scan` with neither `:max_items` nor `:all()`, a `batch_write` or
   transaction with no actions.

Expression *text* (conditions, filters, key conditions, update expressions) is
passed to DynamoDB verbatim and checked by the service, so a syntax error
surfaces as a raised service error at `:send()`.

**Terminal result and async.** `:send()` is async and the only place a request
(and an AWS error) happens. It returns two values, `(envelope, data)`:

| Terminal | `data` |
| --- | --- |
| `describe_table` | the table description table |
| `list_tables` | array of table names |
| `create_table`, `delete_table` | `{name, status, arn}` |
| `update_ttl`, `disable_ttl`, `describe_ttl` | `{status, enabled, attribute?}` |
| `get_item` | the item, or `nil` when it does not exist (`ok` is still `true`) |
| `put_item`, `delete_item` | the old item after `:return_old()`, else `nil` |
| `update_item` | the attributes selected by `:returning()`, else `nil` |
| `query`, `scan` | array of items |
| `batch_get` | array of items, in no particular order |
| `batch_write`, `transact_write` | `nil` |
| `transact_get` | array with one entry per `:get`, the item or `null` (an array cannot hold `nil`) |

The envelope always has `ok`. After a "not ok" answer it has `code` and `data`
is `nil`. Other fields appear where they apply: `count` (`list_tables`,
`query`, `scan`, batches and transactions), `scanned_count` and `last_key`
(`query`, `scan`), `truncated` (`list_tables`), `reasons` (a failed
transaction) and `consumed_capacity` (after `:return_capacity()`; a table
`{total, read?, write?}` for the four item operations, a plain number of
units for everything else).

**Answers versus errors.** Things a script routinely branches on are answers
(`envelope.ok == false`, a stable `envelope.code`, `data == nil`), never
errors. They are the same for every operation:

| `code` | When |
| --- | --- |
| `ResourceNotFound` | the table does not exist (any operation that takes a table) |
| `ResourceInUse` | `create_table` on a table that already exists; `delete_table` on one that is being created or deleted |
| `ConditionalCheckFailed` | a `:condition` failed on `put_item`/`update_item`/`delete_item`, or an action of a transaction failed its condition |
| `TransactionCanceled` | a transaction was cancelled for another reason (a conflicting transaction, throttling, a validation problem); `envelope.reasons` lists why |

A missing *item* is never an error: `get_item` returns `nil` data with
`ok = true`. `ok` is therefore `false` only for these four codes; a script
that wants to survive everything else (throttling, credentials, a bad
expression) wraps the call in `pcall`.

Everything else raises a Luau error. Every raised message is prefixed with the
call that failed (`dynamodb.get_item: …`, `dynamodb.batch_write: …`) and
followed by the SDK's flattened error chain. Bugs (bad arguments) carry the
same prefix.

**Aliasing and replacement.**

| Setter | Repeated call |
| --- | --- |
| `:names(t)`, `:values(t)` | accumulate into one placeholder map (on every builder, `batch_get` included) |
| `:condition(expr[, values])` | replaces the condition text; merges `values` |
| `:filter(expr[, values])`, `:key_condition(expr[, values])` | replaces the text; merges `values` |
| `:set`, `:remove`, `:add`, `:delete` | accumulate clauses |
| `:put`, `:delete`, `:put_all`, `:delete_all` (`batch_write`) | accumulate requests |
| `:get`, `:put`, `:update`, `:delete`, `:check` (transactions) | accumulate actions |
| `:gsi`, `:lsi` | accumulate indexes |
| `:hash_key`, `:range_key`, `:wait`, `:projection`, `:index`, `:start_key`, `:token`, `:page_size`, `:max_items`, `:segment`, `:return_capacity` | replace |
| `:on_demand`, `:provisioned` | replace each other |

A later duplicate placeholder wins on the item builders; on `query`/`scan`
rebinding a placeholder to a *different* value raises at the setter. The
placeholders `#ito_<n>` and `:ito_<n>` are reserved for what the `update_item`
sugar generates; passing one raises.

**Value mapping.** Items are plain tables; the DynamoDB type comes from the
Luau value:

| Luau | DynamoDB |
| --- | --- |
| string | `S` |
| number (an integer-valued one is written `5`, not `5.0`) | `N` |
| boolean | `BOOL` |
| `null` | `NULL` |
| `table.array{…}`, or a non-empty sequence | `L` |
| any other table, an empty one included | `M` |
| `aws.dynamodb.set{…}` | `SS` / `NS` / `BS` |
| `aws.dynamodb.binary(s)` | `B` |

An empty table is a map unless it is marked `table.array{}`, because nothing
else says which was meant. Lists are read back as arrays (marked, so an empty
one serializes as `[]`); maps are read back as plain tables. A table that
mixes array and string keys, an array with gaps, a `nil`, a function or a
`NaN`/infinite number cannot be stored and raises, naming the attribute path
(`a.b[2]`). Use `null` for an explicit `NULL`. Attribute names must not be
empty.

**The read rule for numbers.** DynamoDB numbers carry up to 38 digits; a Luau
number is a double. A stored `N` is returned as a number only if it
round-trips exactly. One that does not (an integer above 2^53, a 38-digit
decimal) **raises** `dynamodb: <attribute path>: number … does not fit a
Luau number exactly` instead of returning a rounded value. The raise
happens while the response is converted, so a single such attribute fails the
whole `:send()`. Every read builder (the four item operations, `query`, `scan`,
`batch_get`, `transact_get`) takes `:big_numbers(mode)` to choose instead:

| `mode` | an `N` that does not fit |
| --- | --- |
| `"error"` (default) | raises, naming the attribute |
| `"string"` | is returned as its exact text (a string), so nothing is lost |
| `"float"` | is returned as the nearest double, losing precision |

Inside a number *set* `"string"` cannot apply (a set holds numbers), so such a
set still raises under it; `"float"` rounds its members.

`aws.dynamodb.set` and `aws.dynamodb.binary` values are userdata in both
directions, so an item read can be written back unchanged. A set has
`:items()` (array, in stored order), `:kind()` (`"S"`, `"N"` or `"B"`) and
`#set`; a binary has `:bytes()`, `#bin` and `==`.

**Pagination.** `query` and `scan` read every item they match, and bill for
it, so a call must say how much it wants: `:max_items(n)` caps the total
returned (the envelope's `last_key` then resumes the walk with `:start_key`),
`:all()` walks every page. With neither, `:send()` raises before any request.
`list_tables` always walks every page (`:max_items(n)` caps it); a table count
is small.

**Default vs explicit client.** `aws.dynamodb` is backed by the *ambient*
configuration, resolved lazily on first use and cached. To reach another
region or account, or DynamoDB Local, build an explicit client with
[`aws.config`](aws-config.md) (`:endpoint_url(...)`); it carries a `dynamodb`
key with exactly the surface documented here.

## `aws.dynamodb.describe_table`

Describe one table.

**Signature:** `aws.dynamodb.describe_table(name: string) -> builder`

**Parameters:**
- `name` — the table name.

**Methods:** `:send()` — async; returns `(envelope, table)`.

**Returns:** `table` has `name`, `status`, `arn`, `item_count`, `size_bytes`,
`creation_time` (RFC 3339), `deletion_protection`, `table_class` and
`billing_mode` (`"PROVISIONED"` or `"PAY_PER_REQUEST"`) where DynamoDB reports
them (absent keys are omitted), `provisioned_throughput` (`{read, write}`),
`key_schema` (array of `{name, key_type}`, `key_type` `"HASH"`/`"RANGE"`),
`attribute_definitions` (array of `{name, type}`) and the arrays
`global_secondary_indexes` (each `{name, key_schema, projection, status,
item_count, size_bytes, arn}`) and `local_secondary_indexes` (the same without
`status`). `projection` is `{type, non_key_attributes}`. The arrays are always
present, empty when there are none.

**Errors:** a missing table is the answer `ok = false, code =
"ResourceNotFound"`. An invalid table name raises at the call
(`dynamodb.describe_table: …`); any other AWS failure raises at `:send()`.

```lua
local r, t = aws.dynamodb.describe_table("users"):send()
if r.ok then print(t.status, t.item_count) end
```

## `aws.dynamodb.list_tables`

List table names, walking every page.

**Signature:** `aws.dynamodb.list_tables() -> builder`

**Parameters:** none.

**Methods:**
- `:prefix(p: string)` — keep only names starting with `p` (applied to the
  listing; the API has no server-side filter). Raises on an empty string.
- `:max_items(n: number)` — stop after `n` names in total. Raises unless
  positive.
- `:send()` — async; returns `(envelope, names)`.

**Returns:** `names`, an array (empty when nothing matches). The envelope
carries `count` and `truncated`, `true` when `:max_items` cut the listing
short.

**Errors:** raises on any AWS failure.

```lua
local r, names = aws.dynamodb.list_tables():prefix("prod-"):send()
print(r.count, #names)
```

## `aws.dynamodb.create_table`

Create a table. A key and a billing mode are required; indexes are optional.

**Signature:** `aws.dynamodb.create_table(name: string) -> builder`

**Parameters:**
- `name` — the table name.

**Methods:**
- `:hash_key(name: string, type: string)` — the partition key; `type` is
  `"S"`, `"N"` or `"B"`. Required.
- `:range_key(name: string, type: string)` — the sort key; optional, and it
  may not name the hash key.
- `:on_demand()` — pay per request.
- `:provisioned(read: number, write: number)` — provisioned capacity, each at
  least 1. Indexes inherit the table's throughput. One of the two billing
  setters is required; the last call wins.
- `:gsi(name: string, spec: table)` — add a global secondary index, `spec` is
  `{ hash = { name, type }, range? = { name, type }, projection? }`. At most
  20. Accumulates.
- `:lsi(name: string, spec: table)` — add a local secondary index (shares the
  table's hash key), `spec` is `{ range = { name, type }, projection? }`. At
  most 5, and the table must have a range key. Accumulates.
- `:wait([timeout])` — after the create call, poll every 2 seconds until the
  table and all its global indexes are `ACTIVE`. `timeout` takes the shared
  delta syntax (`"5m"`, `90`); default ten minutes. Raises at the setter unless
  positive.
- `:send()` — async.

`projection` is `"ALL"` (the default), `"KEYS_ONLY"` or a non-empty array of
attribute names. Index names follow the table-name rules and must be unique
across `:gsi` and `:lsi`. Unknown fields in `spec` raise. An attribute used in
several keys must be declared with the same type everywhere; a mismatch
raises at `:send()`.

**Returns:** `(envelope, {name, status, arn})`. Without `:wait()` the status is
what the create call reported (`"CREATING"`); with it, the last described
status (`"ACTIVE"`).

**Errors:** an existing table is the answer `ok = false, code =
"ResourceInUse"`. A missing key or billing mode, an inconsistent index or a
bad argument raises (`dynamodb.create_table: …`) before any request. A `:wait`
that runs out raises `dynamodb.create_table: timed out after <n>s waiting for
table '<name>' to become ACTIVE` — the table is then still being created.

```lua
local r, t = aws.dynamodb.create_table("orders")
    :hash_key("customer", "S"):range_key("placed", "N")
    :on_demand()
    :gsi("by-status", { hash = { "status", "S" }, range = { "placed", "N" } })
    :wait("5m")
    :send()
if not r.ok then print(r.code) end            --> "ResourceInUse" if it exists
```

## `aws.dynamodb.delete_table`

Delete a table.

**Signature:** `aws.dynamodb.delete_table(name: string) -> builder`

**Parameters:**
- `name` — the table name.

**Methods:**
- `:wait([timeout])` — poll every 2 seconds until the table is gone; same
  timeout rules as on `create_table`.
- `:send()` — async.

**Returns:** `(envelope, {name, status, arn?})`; `status` is what the call
reported (`"DELETING"`), or `"DELETED"` after `:wait()`.

**Errors:** a missing table is the answer `ResourceNotFound`; a table that is
being created or already deleted is `ResourceInUse`. A `:wait` timeout raises
`dynamodb.delete_table: timed out after …`.

```lua
aws.dynamodb.delete_table("orders"):wait():send()
```

## `aws.dynamodb.update_ttl`

Enable time-to-live on one attribute. Items whose `attribute` holds a past
Unix time in seconds are expired by DynamoDB.

**Signature:** `aws.dynamodb.update_ttl(table: string, attribute: string) -> builder`

**Parameters:**
- `table` — the table name.
- `attribute` — the attribute holding the expiry time; non-empty.

**Methods:** `:send()` — async.

**Returns:** `(envelope, {status = "ENABLING", enabled = true, attribute})`.

**Errors:** a missing table is the answer `ResourceNotFound`; any other AWS
failure raises (`dynamodb.update_ttl: …`, for instance when TTL was changed
too recently).

```lua
aws.dynamodb.update_ttl("sessions", "expires_at"):send()
```

## `aws.dynamodb.disable_ttl`

Disable time-to-live. Idempotent: DynamoDB refuses to switch off what is
already off, so this reads the setting first and does nothing when TTL is not
enabled.

**Signature:** `aws.dynamodb.disable_ttl(table: string) -> builder`

**Parameters:**
- `table` — the table name.

**Methods:** `:send()` — async.

**Returns:** `(envelope, {status, enabled, attribute?})`. `status` is
`"DISABLING"` after a change, otherwise the status it already had
(`"DISABLED"`).

**Errors:** a missing table is the answer `ResourceNotFound`; other AWS
failures raise.

```lua
aws.dynamodb.disable_ttl("sessions"):send()
```

## `aws.dynamodb.describe_ttl`

Read a table's TTL setting.

**Signature:** `aws.dynamodb.describe_ttl(table: string) -> builder`

**Parameters:**
- `table` — the table name.

**Methods:** `:send()` — async.

**Returns:** `(envelope, {status, enabled, attribute?})`. `status` is the
service's (`"ENABLED"`, `"ENABLING"`, `"DISABLED"`, `"DISABLING"`); `enabled`
is `true` for `ENABLED` and `ENABLING`; `attribute` is absent when TTL was
never configured.

**Errors:** a missing table is the answer `ResourceNotFound`; other AWS
failures raise.

```lua
local _, ttl = aws.dynamodb.describe_ttl("sessions"):send()
print(ttl.enabled, ttl.attribute)
```

## `aws.dynamodb.get_item`

Read one item by its full primary key.

**Signature:** `aws.dynamodb.get_item(table: string, key: table) -> builder`

**Parameters:**
- `table` — the table name.
- `key` — the primary key as a table, e.g. `{ id = "u1" }` or
  `{ customer = "u1", placed = 1700000000 }`; at least one attribute.

**Methods:**
- `:names(t: table)` — `{ ["#n"] = "attribute" }` placeholders for the
  projection (keys start with `#`, values are non-empty strings).
- `:projection(p: string | table)` — attributes to return: an expression
  string (`"id, #n"`) or an array of strings.
- `:consistent([on: boolean])` — strongly consistent read; `true` when
  called without an argument.
- `:return_capacity([level: string])` — add `consumed_capacity`; `level` is
  `"TOTAL"` (the default), `"INDEXES"` or `"NONE"`.
- `:send()` — async.

**Returns:** `(envelope, item)`; `item` is `nil` when no such item exists.

**Errors:** a missing table is the answer `ResourceNotFound`; other AWS
failures raise `dynamodb.get_item: …`. A stored number that does not fit a
double raises (see the read rule).

```lua
local r, user = aws.dynamodb.get_item("users", { id = "u1" }):consistent():send()
if r.ok and user then print(user.name) end
```

## `aws.dynamodb.put_item`

Write one item, replacing any item with the same key.

**Signature:** `aws.dynamodb.put_item(table: string, item: table) -> builder`

**Parameters:**
- `table` — the table name.
- `item` — the whole item, including its key attributes; a table of
  attributes (values as in the value mapping).

**Methods:**
- `:condition(expr: string[, values: table])` — a condition expression the
  existing item must satisfy; `values` are merged into the placeholder map.
- `:names(t: table)`, `:values(t: table)` — `#name` and `:value`
  placeholders; values convert like item attributes, so you never write
  `{ S = … }`.
- `:return_old([on: boolean])` — return the replaced item as `data`.
- `:return_capacity([level: string])` — as on `get_item`.
- `:send()` — async.

**Returns:** `(envelope, old_item)`; `old_item` is `nil` unless `:return_old()`
was given and an item was replaced.

**Errors:** a failed condition is the answer `ConditionalCheckFailed`; a
missing table is `ResourceNotFound`; other AWS failures raise
`dynamodb.put_item: …`.

```lua
local r = aws.dynamodb.put_item("users", { id = "u1", tags = aws.dynamodb.set{ "a", "b" } })
    :condition("attribute_not_exists(id)")
    :send()
```

## `aws.dynamodb.update_item`

Change attributes of one item in place, creating the item if it is absent
(unless a condition forbids it). Built from clauses; a clause path such as
`a.b[2].c` has each name aliased automatically, so reserved words are safe.

**Signature:** `aws.dynamodb.update_item(table: string, key: table) -> builder`

**Parameters:**
- `table` — the table name.
- `key` — the primary key, at least one attribute.

**Methods:**
- `:set(path: string, value: any)` — assign. The one-argument form
  `:set("n = n + :inc")` takes a raw clause and your own `:values`
  placeholders.
- `:remove(path: string, ...)` — remove one or more attributes (at least one
  path).
- `:add(path: string, value: number | set)` — add a number to a number
  attribute (created at 0), or members to a set. Raises for any other value.
- `:delete(path: string, set)` — remove members from a set. Raises unless
  `value` is a `dynamodb.set`.
- `:condition(expr: string[, values: table])`, `:names(t)`, `:values(t)`,
  `:return_capacity([level])` — as on `put_item`.
- `:returning(what: string)` — what `data` holds: `"NONE"`, `"ALL_OLD"`,
  `"UPDATED_OLD"`, `"ALL_NEW"` or `"UPDATED_NEW"`. Anything else raises at the
  setter. Default: nothing.
- `:send()` — async.

A path segment that starts with `#` is taken as your own `:names`
placeholder; a list index is written `[2]`. A malformed path raises at the
setter. Clauses accumulate across calls and are emitted as one `SET … REMOVE …
ADD … DELETE …` expression.

**Returns:** `(envelope, attributes)` per `:returning()`, else `nil`.

**Errors:** no clause at all raises at `:send()` (`dynamodb.update_item:
nothing to update …`). A failed condition is the answer
`ConditionalCheckFailed`; a missing table is `ResourceNotFound`; other AWS
failures raise `dynamodb.update_item: …`.

```lua
local _, new = aws.dynamodb.update_item("users", { id = "u1" })
    :set("profile.name", "Ada")
    :add("logins", 1)
    :remove("legacy.flag")
    :condition("attribute_exists(id)")
    :returning("ALL_NEW")
    :send()
```

## `aws.dynamodb.delete_item`

Delete one item by key. Deleting an item that does not exist succeeds.

**Signature:** `aws.dynamodb.delete_item(table: string, key: table) -> builder`

**Parameters:**
- `table` — the table name.
- `key` — the primary key, at least one attribute.

**Methods:** `:condition(expr[, values])`, `:names(t)`, `:values(t)`,
`:return_old([on])`, `:return_capacity([level])` and `:send()` — all as on
`put_item`.

**Returns:** `(envelope, old_item)`, `nil` unless `:return_old()` and an item
was deleted.

**Errors:** a failed condition is the answer `ConditionalCheckFailed`; a
missing table is `ResourceNotFound`; other AWS failures raise
`dynamodb.delete_item: …`.

```lua
local r = aws.dynamodb.delete_item("users", { id = "u1" })
    :condition("#s = :s", { [":s"] = "inactive" })
    :names{ ["#s"] = "status" }
    :send()
```

## `aws.dynamodb.query`

Read the items under one partition key, optionally narrowed by a sort-key
condition, from the table or one of its indexes. Reads every matching item,
so it needs `:max_items(n)` or `:all()`.

**Signature:** `aws.dynamodb.query(table: string) -> builder`

**Parameters:**
- `table` — the table name.

**Methods:**
- `:key_condition(expr: string[, values: table])` — required; the key
  condition expression (`"pk = :p and sk > :s"`).
- `:filter(expr: string[, values: table])` — a filter applied after the read
  (still consumes the capacity of what it drops; see `scanned_count`).
- `:names(t: table)`, `:values(t: table)` — placeholders, accumulating.
  Rebinding a placeholder to a different value raises at the setter.
- `:index(name: string)` — query a secondary index.
- `:projection(...)` — attributes to return: separate strings, an array, or
  one expression string.
- `:consistent()` — strongly consistent read (not available on global indexes;
  the service rejects it).
- `:descending()` — sort-key descending.
- `:page_size(n: number)` — items per request; a positive integer.
- `:max_items(n: number)` — stop after `n` items in total. The page size sent
  never exceeds what the cap still allows, so the walk does not read past it.
- `:all()` — walk every page. Required unless `:max_items` is given.
- `:start_key(key: table)` — resume after this key (a non-empty key table, as
  returned in `last_key`).
- `:big_numbers(mode: string)` — what to do with a stored number a double
  cannot hold; see the read rule.
- `:return_capacity()` — add `consumed_capacity` (total units, summed over
  pages).
- `:send()` — async.

**Returns:** `(envelope, items)` — `items` is an array, empty when nothing
matched. The envelope has `count` (items returned), `scanned_count` (items
read before the filter), and `last_key`, present only when `:max_items`
stopped the walk with more left: hand it to `:start_key()` to continue.

**Errors:** a missing table is the answer `ResourceNotFound`. No
`:key_condition`, or with neither `:max_items` nor `:all()`, raises at `:send()`; a bad setter argument raises at the
setter; other AWS failures (including a bad expression) raise `dynamodb.query:
…`.

```lua
local env, items = aws.dynamodb.query("orders")
    :key_condition("customer = :c", { [":c"] = "u1" })
    :filter("#st = :st", { [":st"] = "open" })
    :names{ ["#st"] = "status" }
    :descending()
    :max_items(100)
    :send()
```

## `aws.dynamodb.scan`

Read every item of a table or index, optionally filtered. A scan reads (and
bills for) the whole table, so it needs `:max_items(n)` or `:all()`.

**Signature:** `aws.dynamodb.scan(table: string) -> builder`

**Parameters:**
- `table` — the table name.

**Methods:** `:filter`, `:names`, `:values`, `:index`, `:projection`,
`:consistent`, `:page_size`, `:max_items`, `:all`, `:start_key`,
`:big_numbers`, `:return_capacity` and `:send` — all as on [`query`](#awsdynamodbquery) — and
- `:segment(i: number, n: number)` — read only segment `i` (0-based) of `n`
  parallel segments, for a split scan run from several [`task`](task.md)s.
  Raises at the setter unless `1 <= n <= 1000000` and `0 <= i < n`.

`:key_condition` and `:descending` do not exist on a scan, nor `:segment` on a
query.

**Returns:** `(envelope, items)`, with the same envelope as `query`.

**Errors:** as `query`, without the key-condition requirement; messages are
prefixed `dynamodb.scan:`.

```lua
local _, part = aws.dynamodb.scan("orders"):segment(0, 4):projection("id"):all():send()
```

## `aws.dynamodb.batch_get`

Read many items from one table. The API's own limits are hidden: keys are
sent 100 per request, and keys the service reports back unprocessed
(throttling, the response size cap) are retried with exponential backoff
(50 ms doubling to 2 s, jittered). A round that makes no progress counts
against a budget of 8; once it is spent the call raises instead of spinning.

**Signature:** `aws.dynamodb.batch_get(table: string, keys: table) -> builder`

**Parameters:**
- `table` — the table name.
- `keys` — a non-empty array of key tables, each with at least one attribute.

**Methods:**
- `:consistent()` — strongly consistent reads.
- `:projection(p: string | table)` — attributes to return, as on `get_item`.
- `:names(t: table)` — `#name` placeholders for the projection; replaces any
  earlier call.
- `:return_capacity()` — add `consumed_capacity` (total units over all
  rounds).
- `:send()` — async.

**Returns:** `(envelope, items)`; `items` is an array in no particular order
(a missing key contributes nothing), `envelope.count` is its length.

**Errors:** an empty `keys` array or a bad key raises at the call. A missing
table is the answer `ResourceNotFound`. Duplicate keys in one request and other
AWS failures raise `dynamodb.batch_get: …`. The retry budget raises `dynamodb.batch_get: <n> item(s)
still unprocessed after … attempts without progress`.

```lua
local _, users = aws.dynamodb.batch_get("users", { { id = "a" }, { id = "b" } })
    :projection("id, #n"):names{ ["#n"] = "name" }
    :send()
```

## `aws.dynamodb.batch_write`

Put and delete many items in one table. Requests are sent 25 per call and
unprocessed ones are retried with the same backoff and stall budget as
`batch_get`. **Not atomic:** requests applied before a failure stay applied;
use [`transact_write`](#awsdynamodbtransact_write) when that matters.

**Signature:** `aws.dynamodb.batch_write(table: string) -> builder`

**Parameters:**
- `table` — the table name.

**Methods:**
- `:put(item: table)` — queue one put.
- `:delete(key: table)` — queue one delete; at least one key attribute.
- `:put_all(items: table)` — queue a put per element of a non-empty array.
- `:delete_all(keys: table)` — queue a delete per element of a non-empty
  array.
- `:return_capacity()` — add `consumed_capacity`.
- `:send()` — async.

All four queueing methods accumulate and convert their argument at the setter.

**Returns:** `(envelope, nil)`; `envelope.count` is the number of requests
written.

**Errors:** no requests raises at `:send()` (`dynamodb.batch_write: no
requests …`). A missing table is the answer `ResourceNotFound`; other AWS
failures raise `dynamodb.batch_write: …`; the stall budget raises `dynamodb.batch_write: … still
unprocessed …`.

```lua
local r = aws.dynamodb.batch_write("users")
    :put_all({ { id = "a", n = 1 }, { id = "b", n = 2 } })
    :delete({ id = "z" })
    :send()
print(r.count)                                 --> 3
```

## `aws.dynamodb.transact_get`

Read up to 100 items, across tables, as one consistent snapshot.

**Signature:** `aws.dynamodb.transact_get() -> builder`

**Parameters:** none.

**Methods:**
- `:get(table: string, key: table[, opts: table])` — add one read. `opts` may
  hold `projection` (string or array) and `names` (`{ ["#n"] = "attr" }`);
  any other option raises. Raises at the 101st action.
- `:big_numbers(mode: string)` — as on `query`.
- `:return_capacity()` — add `consumed_capacity`.
- `:send()` — async; raises without a `:get`.

**Returns:** `(envelope, items)`; `items[i]` answers the i-th `:get` — the item
or `null` when it does not exist. `envelope.count` is the number of reads.

**Errors:** bad table names, keys and options raise at the setter. A cancelled
transaction is an answer, as under
[`transact_write`](#awsdynamodbtransact_write); a missing table is the answer
`ResourceNotFound`; other AWS failures raise `dynamodb.transact_get: …`.

```lua
local _, items = aws.dynamodb.transact_get()
    :get("users", { id = "a" })
    :get("orders", { id = 7 }, { projection = "total" })
    :send()
if items[2] == null then print("no such order") end
```

## `aws.dynamodb.transact_write`

Write up to 100 actions, across tables, atomically: all happen or none.

**Signature:** `aws.dynamodb.transact_write() -> builder`

**Parameters:** none.

**Methods:** each adds one action, converts and validates it at the setter,
and raises at the 101st.
- `:put(table, item[, opts])` — `opts`: `condition`, `names`, `values`.
- `:update(table, key, update[, opts])` — `update` is a raw update expression
  string, or the same sugar `update_item` has as one table, with paths aliased
  for you: `{ set = { ["a.b"] = 1 }, remove = { "old" }, add = { n = 1 },
  delete = { tags = aws.dynamodb.set{"x"} } }` (at least one clause; unknown
  keys raise). `opts`: `condition`, `names`, `values`.
- `:delete(table, key[, opts])` — `opts`: `condition`, `names`, `values`.
- `:check(table, key, condition: string[, opts])` — assert a condition on an
  item the transaction does not otherwise change; `opts`: `names`, `values`.
- `:token(t: string)` — a client request token (1–36 characters) that makes a
  retried write idempotent for ten minutes. Replaces any earlier token.
- `:return_capacity()` — add `consumed_capacity`.
- `:send()` — async; raises with no actions.

`opts` is a table; `condition` is a string, `names` is `{ ["#n"] = "attr" }`
and `values` is `{ [":v"] = value }` (converted like item attributes). An
option not valid for the action — or a typo like `conditon` — raises at the
setter rather than silently dropping a safety condition.

**Returns:** `(envelope, nil)`; `envelope.count` is the number of actions.

**Errors:** a cancelled transaction is an answer: `ok = false` with
`envelope.reasons`, an array of `{index, code, message?}` for each action that
did not pass (`index` is 1-based, matching setter order). `code` is
`"ConditionalCheckFailed"` when any action failed its condition, otherwise
`"TransactionCanceled"` (a conflicting transaction, throttling, a validation
problem), where retrying is the script's call. A missing table is the answer
`ResourceNotFound`. Other AWS failures raise `dynamodb.transact_write: …`.

```lua
local r = aws.dynamodb.transact_write()
    :put("users", { id = "a", n = 1 }, { condition = "attribute_not_exists(id)" })
    :update("counters", { id = "c" }, { add = { n = 1 } })
    :delete("old", { id = "z" })
    :check("flags", { id = "f" }, "enabled = :t", { values = { [":t"] = true } })
    :send()
if not r.ok then print(r.code, r.reasons[1].index) end
```

## `aws.dynamodb.set`

Build a DynamoDB set. The member type decides the set type: strings give
`SS`, numbers `NS`, [`aws.dynamodb.binary`](#awsdynamodbbinary) values `BS`.

**Signature:** `aws.dynamodb.set(members: table) -> Set`

**Parameters:**
- `members` — a non-empty array of members of one kind, without duplicates.
  Strings must be non-empty.

**Returns:** a `Set` userdata with `:items()` (array), `:kind()` (`"S"`,
`"N"` or `"B"`) and `#set`. A set read from DynamoDB is the same type.

**Errors:** raises `dynamodb.set: …` for a non-table, an empty list, mixed
kinds, a duplicate, an empty string or a non-finite number.

```lua
local tags = aws.dynamodb.set{ "red", "blue" }
print(tags:kind(), #tags)                      --> S   2
```

## `aws.dynamodb.binary`

Wrap raw bytes so they are written as DynamoDB binary (`B`) rather than a
string.

**Signature:** `aws.dynamodb.binary(bytes: string) -> Binary`

**Parameters:**
- `bytes` — the bytes; any Luau string, including non-UTF-8.

**Returns:** a `Binary` userdata with `:bytes()` (the string back), `#bin` and
`==`.

**Errors:** raises `dynamodb.binary: …` for a non-string. A plain string that
is not valid UTF-8 raises when stored; wrap it in `binary`.

```lua
aws.dynamodb.put_item("blobs", { id = "x", data = aws.dynamodb.binary("\0\1\2") }):send()
```
