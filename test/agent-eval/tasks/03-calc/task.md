Write `main.ptl`, a Petal program containing a small arithmetic expression
parser and evaluator. Represent the parsed expression as a tree, using an enum
for the node kinds, and evaluate that tree.

The grammar: non-negative integer literals, binary `+ - * /` with the usual
precedence (`*` and `/` bind tighter than `+` and `-`, all left-associative),
unary minus (which may be repeated, e.g. `--5`), parentheses, and spaces
anywhere between tokens. `/` is integer division truncating toward zero
(`-7 / 2` is `-3`). Evaluate with integers only.

For each of these inputs, in this order:

```
1 + 2
2 + 3 * 4
(2 + 3) * 4
10 / 3
-7 / 2
2 * -(3 + 4)
100 - 10 - 1
8 / 2 / 2
((1))
5 / (3 - 3)
1 +
2 * (3 + 4
4 $ 4
--5
```

print one line `<input> => <result>`, where `<input>` is the input string
exactly as given and `<result>` is the integer value, `error: division by zero`
when evaluation divides by zero, or `error: syntax` when the input cannot be
tokenized or parsed in full. For example `1 + 2 => 3`.
