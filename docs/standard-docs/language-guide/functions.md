# Functions

Functions are declared with `fn`. The last expression is the implicit return value:

```petal
fn add(a, b)
  a + b

print(add(2, 3))  # 5
```

The implicit return reaches into a trailing `if`, `match` or `for`, and a
function declared `-> nil` has none at all — see
[Implicit Return Values](../syntax/implicit-return-values.md) for the whole rule.

Use `return` for early exit:

```petal
fn magnitude(x)
  if x < 0 then
    return -x
  x
```

## Named Arguments

An argument may be written `name: value`, binding it to the parameter of that
name rather than to its position. Positional arguments come first. Lambdas,
methods and builtins take names too.

```petal
fn scale(value, by, offset)
  value * by + offset

print(scale(2, by: 10, offset: 1))    # 21
print(scale(by: 10, offset: 1, value: 2))  # 21
```

See [Named arguments](../syntax/function-overloading.md#named-arguments) for the
rules, the errors, and how names work on builtins.

## Default Parameter Values

A parameter may be given a default with `= expression`. A call that leaves the
argument out gets the default, and a later parameter can be reached by naming
it. The default is evaluated on every call that omits the argument, never once
at declaration, and it may use the parameters declared before it.

```petal
fn greet(name, greeting = "Hello", punct = "!")
  "{greeting}, {name}{punct}"

print(greet("Ada"))                  # Hello, Ada!
print(greet("Ada", "Hi"))            # Hi, Ada!
print(greet("Ada", punct: "?"))      # Hello, Ada?
```

See [Default parameter values](../syntax/function-overloading.md#default-parameter-values)
for the full rules.

## Calling with a list or record of arguments

`f(...args)` calls `f` with arguments that are data. What `args` holds
decides how they bind:

- a **list** supplies arguments **by position** — `f(...[1, 2])` is `f(1, 2)`;
- a **record** supplies arguments **by parameter name** —
  `f(...{b: 2, a: 1})` is `f(a: 1, b: 2)`.

```petal
fn toll(id: string, cents: int = 5, note = "none")
  "{id}: {cents} ({note})"

print(toll(...["bridge", 25]))                # bridge: 25 (none)
print(toll(...{id: "bridge", note: "peak"}))  # bridge: 5 (peak)

let request = {id: "tunnel", cents: 40}
print(toll(...request))                       # tunnel: 40 (none)
```

Positional arguments may come first, and the spread is always the last
argument: `toll("bridge", ...rest)`. A list then continues the positions and a
record names the parameters that are left. A named argument cannot be written
beside a spread — put it in the record (`toll(...{...request, note: "x"})`).

The call is the one that would have been written out, so everything about a
call holds:

- **Defaults are honoured.** A parameter with a
  [default](#default-parameter-values) may be left out of the record or off
  the end of the list.
- **The errors are the written call's**, and each names what is wrong:
  a key that is no parameter is `toll() has no parameter named 'sents'`, a
  required parameter left out is `toll() is missing a value for parameter
  'id'`, a parameter given by position and again by name is `toll() got
  multiple values for parameter 'id'`, and a list that is too long is
  `toll() expects 1-3 arguments, got 4`. A record with an unknown key is an
  error rather than being ignored: filter it first if the data is loose.
- **Anything callable takes one**: a `fn`, a lambda or closure held in a
  variable or a record field, a module's function (`lib.scale(...args)`), an
  [overloaded](../syntax/function-overloading.md) function (the list's length, or the
  record's keys, pick the variant), a class constructor (`Rect(...{w: 3, h:
  4})`), a method (`r.grow(...{by: 2})` — the receiver is still the first
  argument), and a builtin, which binds a record against the parameter names
  its [reference entry](../builtins/index.md) shows (`clamp(...{value: 15, lo: 0, hi:
  10})`). The variadic builtins (`print`, `format`) take a list and refuse a
  record, as they refuse a named argument.
- Spreading anything but a list or a record is an error (`A spread argument
  (...) must be a list (arguments by position) or a record (arguments by
  parameter name), got int`).

Together with [`fn_info`](../builtins/introspect.md#fn_info), which reports a function's
parameters as data, this makes a table of functions callable from data — a
command bus, or the tools an agent may call — with each one declared once:

```petal
fn toll(id: string, cents: int = 5)
  "toll on {id} is {cents}"
fn close(id: string)
  "{id} closed"

let tools = {toll: toll, close: close}

fn call_tool(name, args)
  let f = tools[name] ?? nil
  if f == nil then return "no tool named {name}" end
  # The declaration is the schema: reject a key it does not have.
  let known = fn_info(f).params.map(fn(p) -> p.name)
  for key in keys(args) do
    if !contains(known, key) then return "{name} has no parameter {key}" end
  f(...args)

print(call_tool("toll", {id: "bridge", cents: 25}))  # toll on bridge is 25
print(call_tool("close", {id: "tunnel"}))            # tunnel closed
print(call_tool("close", {name: "tunnel"}))          # close has no parameter name
```

`petal lint` does not look inside a spread: what the call binds is known only
when it runs.

## Recursion

```petal
fn factorial(n)
  if n <= 1 then 1
  else n * factorial(n - 1)
```

Calls may nest 20,000 deep (5,000 on the way to a `state`). A recursion that goes deeper, usually one that never reaches
its base case, stops with an error rather than running out of memory:

```
Error: Stack overflow: more than 20000 nested calls. A recursive function that never reaches its base case causes this; if the recursion is meant to be this deep, rewrite it as a loop [line 1, column 13]
  |
1 | fn f(n) 1 + f(n + 1) end
  |             ^^^^^^^^
Stack trace:
  in f() [line 1, column 13]
  ... previous line repeated 19997 more times
  in f() [line 2, column 7]
```

A function that recurses through a callback (`map(xs, fn(x) -> walk(x))`) has
a lower limit, because each callback level also uses the native stack. The
limit is a native-stack budget, not a count, so it varies with the build and
the shape of the call: a release build stops a one-element `map` recursion at
256 levels with `Stack overflow: callbacks nested 256 deep`, and a debug build
at 29 (measured 16 October 2026). A tree walk is fine. A recursion as deep as a list is long is not, so write that one as a
loop.

## Declaration order: top-level `fn`s are hoisted

A top-level `fn` is usable **above** where it is written, so declaration order
inside a file does not matter and mutual recursion works. Every declaration's
rule, in one table, is in [Declaration order](../syntax/declaration-order.md).

```petal
fn is_even(n)
  if n == 0 then true else is_odd(n - 1) end

fn is_odd(n)
  if n == 0 then false else is_even(n - 1) end

print(is_even(10))  # true
```

The hoist is deliberately conservative, because moving a declaration must never
change what it captures. A top-level `fn` stays exactly where it is written when

- its body mentions something the file computes at run time (a top-level
  `var` or `state`, or a `let` that is reassigned or whose initializer calls a
  function or holds one), or
- a statement above it *reads* a name it shadows — so `let old_max = max` above
  `fn max` still reads the builtin.

A `let` (or `let X = const(…)`) built only from literals, operators, lists and records of
them, enum variants and other such bindings does not count for the first rule:
it is itself in place before the file's first statement, so a function that
reads it is still hoisted.

The second rule needs the read. A name simply being in scope is not enough: a
plain import such as `import ui` binds hundreds of bare names in a module, and
a library's own `fn spinner` must still win for the calls in that module even
though `spinner` is also a `ui` export. Only a read that captures the older
meaning holds a declaration back.

For the one case that leaves — a top-level *call* to a declaration below it that
was not hoistable — the compiler warns "call to `h` before its declaration" at
compile time, so the runtime `Cannot call nil` at the call site does not
arrive unexplained. A reference from *inside* another function body is always
fine: that body runs after the whole file has.

## Lambdas

Anonymous functions use `fn` without a name:

```petal
let double = fn(x) -> x * 2
print(double(5))  # 10
```

A lambda body can also be a block, indented under the `fn(…)` or written on
its line and closed with `end`, and a lambda that takes no arguments may leave
the parameter list out altogether:

```petal
let describe = fn(x)
  print(x)
  x * 2

let answer = fn -> 42        # argless arrow lambda
let greet = fn print("hi") end
let nothing = fn end         # empty body, returns nil
```

Argless lambdas are the usual way to pass a callback that needs no arguments:

```petal
on_click(fn set_count(count + 1) end)
```

**Wart:** after `fn`, a leading `(` is *always* parsed as the parameter list,
so an argless lambda's body cannot begin with a parenthesized expression.
`fn (a + b) * 2 end` reads `(a + b)` as a parameter list and is an error.
Write `fn -> (a + b) * 2` instead.

## Closures

Functions capture variables from their enclosing scope:

```petal
fn make_adder(n)
  return fn(x) -> x + n

let add5 = make_adder(5)
print(add5(10))  # 15
```

A captured `let` is captured by value, where the function is written: a
rebinding of the name further down is not seen by the function. A `var` is
shared instead, and read inside the function with `get`. See
[Reading a cell](../syntax/var.md#reading-a-cell-get) and
[Capture lag](../syntax/var-rules.md#capture-lag).

## Pipe Operator

The pipe operator `|>` passes a value as the first argument to a function:

```petal
let result = [3, 1, 2] |> sort |> reverse
print(result)  # [3, 2, 1]
```

## Method Syntax

Dot notation desugars to a function call with the receiver as the first argument:

```petal
fn greet(person)
  print("hello, {person.name}!")

let alice = {name: "Alice"}
alice.greet()  # same as greet(alice)
```

This is the last of four things `value.name(...)` can resolve to; a callable
record field and a [class's methods](classes.md#resolution-order) are tried first.

## Function Overloading

Petal supports defining multiple functions with the same name but different
numbers of parameters. Dispatch happens at runtime by argument count (and,
for a variant with [default parameter values](#default-parameter-values), by
which variant accepts the call):

```petal
fn greet()       print("hi") end
fn greet(name)   print("hi", name) end
fn greet(a, b)   print("hi", a, b) end
```

See [Function overloading, named arguments and default parameters](../syntax/function-overloading.md) for the full rules.

## See also

- [Function overloading, named arguments and default parameters](../syntax/function-overloading.md)
- [Implicit return values](../syntax/implicit-return-values.md)
- [Declaration order](../syntax/declaration-order.md)
