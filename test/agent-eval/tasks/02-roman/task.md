Write a Petal module `roman.ptl` that exports (makes public) two functions:

- `to_roman(n)` — the Roman numeral for the integer `n` as an uppercase string,
  using the standard subtractive forms (4 = "IV", 9 = "IX", 40 = "XL",
  90 = "XC", 400 = "CD", 900 = "CM"). For `n` outside 1..3999 it returns `nil`.
- `from_roman(s)` — the integer value of a Roman numeral string, accepting
  upper or lower case. It returns `nil` for the empty string and for any
  string that is not the canonical numeral of some number in 1..3999 (so
  "IIII", "IC", "VX" and "ABC" all give `nil`).

Another file in the same directory will `import ./roman` and call both
functions. Also write Petal tests for your module (Petal has a built-in way to
write and run tests) and make sure they pass.
