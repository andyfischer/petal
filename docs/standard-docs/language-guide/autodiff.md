# Automatic Differentiation

The `autodiff` package measures how a function's output moves when its input
moves, by calling it with the input nudged (finite differences), and solves
for the inputs that reach a goal:

```petal
import autodiff
fn f(x)
  x * x + 2.0 * x

let d = deriv(f, 3.0)
print(round(d.value, 6), d.quality)   # 8.0 smooth

# The input that makes f(x) == 15
let s = solve(fn(xs) f(xs[0]) end, [1.0], 15.0)
print(round(s.xs[0], 4))              # 3.0
```

The answer is a close approximation; `quality` says how far to trust it.
`jacobian` handles functions of several inputs and outputs, and every probe
runs inside `speculate`, so `f` may read `state` or draw. See
[Differentiation and solving: the `autodiff` package](differentiation.md).

## See also

- [Differentiation and solving](differentiation.md)
- [`speculate`](speculate.md)
