# Proposal: strict nil checking

Status: **deferred, undecided.** Nullable types (`T?`) shipped on 2026-11-09 as
annotations only ([Type annotations](../standard-docs/language-guide/types.md#type-annotations)):
a `T?` value is accepted wherever a `T` is, with no warning, because the
checker does not track where `nil` can flow. This is the second phase, which
would.

It would produce new warnings in existing code, so it needs a prototype
measured against the corpus before it is decided.

## Design sketch

- `join(T, Nil) = T?`, `join(T, T?) = T?`.
- `a?.b` is `typeof(b)?`. `a ?? b` with `a: T?` is `T` when `b` is a `T`.
- Narrowing:
  - in the then-branch of `if x != nil`;
  - after `if x == nil then return … end`;
  - in the right operand of `x != nil && …`.
- **Warning:** "`x` may be `nil` here (declared `T?`); test it or use `??`"
  when a `T?` reaches a `T` slot or has a field read.

## Open questions

- **Whether to do it, and how loud it is.** Prototype `join(T, Nil) = T?` plus
  narrowing, lint the corpus, and count the new warnings. The language owner
  decides whether strict nil checking is ever on by default.
- **Narrowing on truthiness.** Should `if x then` narrow a `record?`? Petal's
  falsy `0` and `""` make that wrong for `int?` and `string?`. It would be
  correct only for types with no falsy values.

Warnings about missing record keys wait on this.
