Write `main.ptl`, a Petal program that builds a large text report in memory
and prints some facts about it.

The report is one string made of 400,000 lines, for i = 0, 1, ..., 399999,
each `<i>: <v>` where v = (i * i) mod 9973, every line ending with a newline
(`\n`), the last one included.

Print exactly four lines:

```
characters: <the report string's length in characters>
lines: <the number of lines in the report>
multiples of 7: <how many lines have a v divisible by 7>
last line: <the report's last line, without its newline>
```

The whole program must finish in under 10 seconds.
