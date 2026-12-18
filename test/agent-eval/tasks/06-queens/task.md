Write `main.ptl`, a Petal program that solves the N-queens puzzle by
backtracking.

For each n from 1 to 10, print a line `<n>: <number of solutions>`.

Then print the first solution for n = 8 as 8 lines of 8 characters (`Q` for a
queen, `.` for an empty square), row 0 first. "First" means the
lexicographically smallest when a solution is read as the list of queen
columns for rows 0..7, i.e. the first one found by trying columns in
increasing order in each row.

The whole program must finish in under 10 seconds.
