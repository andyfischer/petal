Write `main.ptl`, a Petal program that parses this CSV text (embed it in the
program as a string) and prints it as an aligned table.

```
name,city,qty,price
"Widget, large",Oslo,12,3.5
Gadget,"São Paulo",3,120
"The ""Best"" Bolt",Lima,1500,0.05
Nut,,40,0.1
```

CSV rules: fields are separated by commas; a field may be wrapped in double
quotes, in which case it may contain commas, and `""` inside it stands for one
`"`. The first line is the header.

Output:

1. A header row: the CSV header plus a fifth column `total`.
2. A separator row.
3. One row per record. `qty` is printed as an integer, `price` and `total`
   (`qty * price`) with exactly 2 decimals; an empty city prints as `-`.
4. A last line `grand total: <sum of totals, 2 decimals>`.

Each column is as wide as its widest cell (header included, counting
characters, not bytes). Text columns (name, city) are left-aligned and padded
with spaces on the right; number columns (qty, price, total) are
right-aligned. Cells are joined with ` | `. The separator row is each
column's width in `-` characters, joined with `-+-`. For example, the first
two lines of the output are:

```
name            | city      |  qty |  price |  total
----------------+-----------+------+--------+-------
```
