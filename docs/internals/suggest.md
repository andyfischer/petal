# A suggestion channel (`petal suggest`)

`core/src/suggest/` is the command. It has four kinds of suggestion:

| Kind | Code |
|---|---|
| Type annotations | `core/src/typecheck/infer.rs` |
| Named arguments | `core/src/suggest/named_args.rs`, over the callee resolution in `core/src/named_calls.rs` |
| Loop-tail return types | `core/src/suggest/return_types.rs` |
| Advice (no rewrite) | `core/src/suggest/advice.rs` |

The command reference is in `petal help suggest`
(`core/src/cli/help/suggest.txt`). Sections 2–6 below are about the
type-annotation kind; the later sections take the named-argument kind, advice,
and loop-tail return types in turn.

**`suggest` does not promise to preserve the IR.** `-> nil` is suggested
*because* it changes what a function compiles to. What the command promises is
narrower and per kind: each edit is held to the strongest proof that is true of
it, the report says which proof that was, and an edit whose safety depends on
callers the analysis cannot see is never written. See "Return types for loop
tails" below.

## 1. Why a third channel

A warning and a lint rule are the other two ways to say something about source,
and neither fits a judgement.

| Channel | Verdict | Applied |
|---|---|---|
| `petal lint` | a **warning** — this is wrong | never |
| `petal lint` | a **normalization** — this is not how we write it | automatically, `--fix` |
| `petal suggest` | a **proposal** — this might be what you meant | only on request |

The distinction that matters is not how confident the tool is, it is who
decides. A warning claims the code is wrong; a lint rule claims there is one
right spelling. A type annotation is neither. `fn probe(r)` is not wrong, and
`r: record` is not the only right spelling of it — it is a judgement about
what the function is *for*, and the author is the one who knows.

So the channel is proposal-shaped: it reports with evidence, it never runs
during a compile, it cannot fail a build, and applying is an explicit act with
its own gate.

## 2. What it infers

Function **parameter** types and **return** types. Not `let` bindings: an
annotation on a local is checked at exactly one place, its own initializer,
which is the place that already told the checker the type. It buys
documentation and nothing else, and there are a great many of them.

## 3. The evidence

For a parameter, three sources, in `typecheck/infer.rs`:

- **Call sites.** What callers actually pass. Literal arguments make this
  productive in wholly un-annotated code: `ease_flag(true, 18.0)` says `bool`
  and a number outright.
- **Flows-into.** The parameter is handed straight to a call whose matching
  parameter *is* annotated. This is the source that compounds — see §5.
- **Field reads.** `r.w` proves `r` is record-shaped.

For a return type: the body's tail expression, and every explicit `return`.

Evidence is gathered by the type checker itself, on its ordinary walk, behind
a `collect_inferences` flag that an ordinary compile leaves off. There is no
second analysis to keep in step with the first: what `suggest` believes about
a type is by construction what the compile check believes about it.

### Rejected sources, and why

**Arithmetic.** `x * 2.0` looks like it proves `x: num`. It does not: `vec2`
and `vec3` are multiplicative too, and `vec2(1,2) + 2.0` is a `vec2`. Petal's
`+` rejects strings and lists, which is not the same as proving `num`.

**Truthiness.** `if p then …`, `!p` and `p && q` all accept any value, and the
logical operators *return* one (`0 || 42` is `42`), so none of them proves
`bool`. This is why bloom's `on`/`trigger` parameters get no suggestion even
though a reader can see they are flags.

**A field read naming a class.** Reading `.x`, `.y`, `.w` and `.h` picks out
`Rect` uniquely, but a plain `{x, y, w, h}` record has the same fields and is
*not* assignable to a class, and `petal-ui`'s `point_in(px, py, r)` is called
both ways. Field reads conclude `record`; the matching class is reported as a
hint the author can narrow to by hand.

## 4. A parameter is a precondition, a return type is a promise

The two slots want opposite defaults.

**Numeric evidence about a parameter always concludes `num`.** The callers
this compile happens to see are not the callers there are: one call passing
`18.0` does not make the parameter a `float`, and three passing `18` do not
make it an `int`.

**A return type keeps the precise type** the body produces. `-> float` on a
function whose tail is a `float` is exactly true, and narrowing it to `num`
would throw away what callers can rely on. It widens only when the body really
does produce two different numeric types.

This is why `binary_type` answers `num` for `num + int` and not `any`:
otherwise writing the annotation this tool most often proposes would erase
every inference downstream of it.

## 5. Suggestions compound

An applied annotation is evidence for the next pass, through the flows-into
source.

Re-running to a fixpoint is the intended workflow, and `suggest` reaching
silence is a real statement about the file.

## 6. Safeguards

Three, layered.

**The evidence rules are the first gate**, and they are the important one:
everything in §3 concludes a type only when every observation agrees, and
`any` counts as silence rather than as disagreement. A slot whose evidence
conflicts gets no suggestion at all.

**Ambiguity is dropped.** Evidence is keyed by `(name, arity)` with no module
in it, matching the checker's own signature table. A key that more than one
module declares is dropped rather than suggested from a mixture.

**`--apply` is verified.** The rewritten source must compile, and must gain no
type-checker warning the original did not already have. That gate is what
makes the whole thing safe to iterate: a suggestion is a *claim* about a type,
and the checker is the thing that verifies claims, so a wrong inference costs
a refusal rather than a file. Baselining against the original matters —
plenty of working files carry a warning already, and counting those would
refuse every suggestion in them for an unrelated reason.

**Insertion is by splice, never by reprinting.** `Param` carries no span, so
the insertion point is scanned out of the declaration's own source text and
re-validated against it before it is accepted (the same discipline
`lint`'s cast rule keeps). A scan that goes wrong costs a suggestion, never a
corrupted file. Comments and layout inside a parameter list survive.

IR equality is not an invariant of the type-annotation kind and so is not the
`--apply` gate: an annotation that pins a method call's receiver to one class
deliberately changes codegen (see [type-checker.md](type-checker.md),
"Annotations drive static dispatch").

## 7. What it does not find

Everything it says is right, and it stays silent on a good part of what a human
would write. Each gap is a specific missing analysis:

- **`state` and `var` tails.** `ease_to` ends in `v`, a `state` binding, which
  types as `any` by design — a `set` can retype the cell from anywhere. So no
  return type, and the whole chain of functions ending in `ease_to(...)` is
  blocked behind it.
- **Flag parameters.** `on`, `trigger`, `enabled` are obviously `bool` to a
  reader and unprovable to the checker, per §3.
- **Defensive casts.** bloom writes `float(dur)`, `float(i)`, `float(step_s)`
  at nearly every use of a numeric parameter. `float()` accepts a string, so
  each of those casts *destroys* the evidence its argument would otherwise
  have carried. A library that annotated instead of casting would need neither.

## 8. What belongs on this channel

Rules that propose rather than enforce: naming (extracting a repeated literal
or subexpression to a `let`), and style preferences where neither form is
wrong. A normalization with one right answer belongs in `petal lint`
([fmt-and-lint.md](fmt-and-lint.md) §6).

## 9. Verification recipe

```bash
cd core && cargo test --lib typecheck::infer::   # the evidence rules
cargo test --test all suggest::                        # the command, end to end
(cd ../cli && cargo test --test suggest_return_types)  # loop-tail return types

B=cli/target/debug/petal
$B suggest -I core-stdlib core-stdlib/bloom/src/motion.ptl
$B suggest --json -e 'fn f(a)
  len(a)
end
print(f([1]))'

# The corpus check: apply everywhere in a scratch copy, then require the IR
# to be unchanged for every file that was rewritten.
```

## 10. Named arguments

The second kind of suggestion: write a long positional call with its
parameter names. It differs from annotations in what it claims — not "this is
probably what you meant" but "this is exactly what you wrote" — and so in what
proves it.

**Analysis from the IR, not the checker.** The checker's knowledge of a callee
is keyed by bare name across the whole compilation, which is the right
looseness for a warning and the wrong one for a rewrite. The compiled program
has the exact answer: a call term's callee edge, followed back through copies,
closure captures and function cells to the `MakeClosure` or `MakeOverloadSet`
that produced it (`named_calls::CallResolver`). SSA makes shadowing and
rebinding a non-question — a rebound name is a different term, and a join is a
phi, which does not resolve.

**The proof is IR equality, extended rather than weakened.** A call term keeps
the names its arguments were written with, so a named call and a positional
one are different IR and `ir-equal` says so. `ir_equivalent_modulo_named_args`
compares everything as strictly as before, and for a pair of calls whose
written names differ it resolves both callees with the same resolver and
accepts the pair only when each side selects the same variant
(`backend::calls::accepts_call`, the runtime's own definition) and binds every
argument to the same slot. An unresolvable callee is a difference. A builtin
the `Env` registers never reaches the comparison at all: the compiler has
already put its named arguments in positional order.

**True names are a separate question from a safe rewrite.** A variant that
serves two shapes on one count (the `ui` prelude's "also positionally"
declarations) would lend the wrong shape's names to a call that is provably
unchanged by them. The suggestion is withheld whenever the variants accepting
a call disagree on what its positional arguments are called.

The noise rules — which leading arguments stay positional, and which calls
are not worth naming at all (a bare `(r, g, b)` colour, a function literal
under a one-letter name, a call that would mostly echo its own arguments) —
are in the module docs of `suggest/named_args.rs` and in `petal help suggest`. The rewrites
they hold back are provably safe and read worse than the call they replace.

## 11. Advice: a suggestion with no rewrite

Everything above ends in text to splice, behind a proof that splicing it is
safe. That is the wrong shape for a finding like "this loop is an insertion
sort": the detection is a heuristic, the replacement depends on intent
(`sort` with the comparator already written? `sort_by` with a key?), and no
equivalence check could vouch for it. `petal lint` cannot hold it either —
every lint rule carries a verified fix.

So `petal suggest` has a kind with no rewrite, `advice` (`suggest/advice.rs`): a
place, a comment, and a rule name. It carries no edit, which is what keeps the
rest of the command's guarantees intact — `--apply` and `--verify` only ever
look at the rewriting kinds, and a `--json` consumer sees an empty `edits`.

The bar for a rule: right often enough to be worth reading, and impossible to
make exact enough for a lint fix. A false positive costs a line of output. An
example is `hand-written-sort`, which points at an insertion sort where
`sort(list, compare)` or `sort_by` would do.

## 12. Return types for loop tails

A `for` in tail position collects a list, and a function's tail is its
implicit return ([Implicit Return Values](../standard-docs/syntax/implicit-return-values.md)).
So an un-annotated function that ends in a loop is one of two different
things, and the source does not say which:

```
fn squares(xs)                 fn draw_all(items)
  for x in xs do x * x end       for it in items do draw(it) end
end                            end
```

The first is a mapping. The second builds, returns and drops a list of
whatever `draw` yields on every call. `-> nil` turns the implicit
return off, so the second has a one-word fix, and `suggest/return_types.rs` is
the kind that finds it (`--only return-types`).

**The evidence is how the function is called**, read from the AST by mirroring
the compiler's own value-position rule:

| Calls in view | Suggestion | `--apply` |
|---|---|---|
| some call uses the result | `-> list` | written; proven IR-equal |
| called, none uses the result | `-> nil` | written; compiles, no new warning |
| never called, or `pub` | both options, under `choose:` | skipped |

A call that is the tail of another un-annotated function is neither used nor
discarded — its result is that function's result — so usage is propagated
through such forwarding to a fixpoint. It only ever rises (unused → unknown →
used), which is what makes the order of resolution irrelevant.

**Matching is by name, and every doubt is resolved away from `-> nil`.**
Callee resolution here is deliberately cruder than the named-argument kind's:
that one proves a rewrite changes nothing, and needs the exact callee; this one
only needs to never *miss* a use. So a call counts toward every declaration of
that bare name (overload variants share their evidence; a method is matched by
its method name on any receiver), a `--from` file's calls count by name, a
tail call in a `--from` file is a use, a lambda's tail is a use, and a function
that is ever read as a value instead of called is "unknown".

**This is the one kind that is not IR-preserving.** `-> list` tells the checker
something already true, so it gets the strong proof: `ir_equivalent` on the
compiled programs. `-> nil` cannot be held to the IR — the changed IR is the
suggestion. It is behaviour-preserving exactly when no caller reads the list,
and that is an analysis result rather than something a recompile can check, so
the gate is the weaker one (compiles; gains no warning) and the safety comes
from where the suggestion is *withheld*:

- a `pub` function, whose callers are in other files;
- a function nothing in view calls — in a UI app or an embedding that is
  usually one the host calls by name, and the host is not in view either;
- a function passed around as a value;
- a function whose name some inner scope also binds (a `let`, a parameter, a
  loop or pattern variable, a nested `fn`): a statement call through that name
  may be a call to the local, and matching is by name.

Those are reported with both options and never written. `--json` says so per
item (`"preserves_ir": false`, `"usage": "unknown"`, empty `edits`).

**Scope: loop tails only.** "Every un-annotated function whose result no
caller uses" is not the scope on purpose. A function that ends in `count + 1`
and is called as a statement is not costing anything, and `-> nil` there would
be a claim about intent with no payoff; a loop tail is the case where the
implicit return has a real cost (an allocation per call) and where the
ambiguity is in the language rather than in the author's head. A body with a
`return <value>` of its own is skipped — the declaration would have to describe
that exit too — and a tail where only some branches end in a loop gets `-> nil`
or nothing, since there is no single type to name when it is used.

**Against the other kinds.** The type-annotation kind never proposes a return
type for a loop tail on its own (a `for` statement has no type to the checker),
but if it does have an answer for the slot, that one wins and this kind is
dropped for the function, so the two never insert at the same place. Return
types are proven after annotations and before named arguments, and each kept
edit becomes the baseline for the next.

Tests: `suggest::return_types::tests` (the analysis) and
`cli/tests/suggest_return_types.rs` (the command, including that an applied
`-> nil` is a different program under `petal ir-equal` and prints the same).
