Write `main.ptl`, a Petal program that processes a list of bank transactions.
Use a Petal `class` for accounts (with at least a name and an integer
balance), and give it methods for depositing and withdrawing.

Put these transactions in your program, as data, in this order:

| id | kind     | details                              |
|----|----------|--------------------------------------|
| 1  | open     | alice, amount 100                    |
| 2  | open     | bob, amount 50                       |
| 3  | deposit  | alice, amount 25                     |
| 4  | withdraw | bob, amount 80                       |
| 5  | transfer | from alice to bob, amount 60         |
| 6  | withdraw | carol, amount 10                     |
| 7  | open     | carol, amount 0                      |
| 8  | transfer | from bob to carol, amount 200        |
| 9  | deposit  | carol, amount -5                     |
| 10 | transfer | from bob to carol, amount 110        |
| 11 | open     | alice, amount 5                      |
| 12 | withdraw | alice, amount 65                     |
| 13 | transfer | from carol to carol, amount 1        |

Rules, checked in this order; the first that applies rejects the
transaction, which then changes nothing:

1. For deposit, withdraw and transfer, an amount of 0 or less: `invalid amount`.
2. `open` of a name that already has an account: `duplicate account`.
   Any other kind naming an account that does not exist (either side of a
   transfer): `no such account`.
3. A transfer from an account to itself: `same account`.
4. A withdraw or transfer of more than the source balance: `insufficient funds`.

`open` creates the account with the amount as its starting balance (this is
not a movement). Each accepted deposit or withdraw is one movement on that
account; an accepted transfer is one movement on each of the two accounts.

At the end print each account, sorted by name, as
`<name>: <balance> (<n> movements)`, then a line `rejected:`, then one line
per rejected transaction in id order, indented by two spaces, as
`#<id> <reason>`.
