Write `main.ptl`, a Petal program that runs Conway's Game of Life on a 10x10
board that wraps around at the edges (a torus: the row above row 0 is row 9,
the column left of column 0 is column 9).

The starting board (`#` alive, `.` dead), row 0 first:

```
..........
..#.......
...#......
.###......
..........
..........
......###.
..........
........##
........##
```

Rules: a live cell with 2 or 3 live neighbours (of its 8) lives on; a dead
cell with exactly 3 live neighbours becomes alive; every other cell is dead in
the next generation.

Run 12 generations. After generations 4, 8 and 12, print a line
`generation <g>: <count> alive` followed by the 10 rows of the board in the
same `#`/`.` format.
