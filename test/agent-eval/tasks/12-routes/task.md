Write `main.ptl`, a Petal program that finds shortest routes in an
undirected weighted graph. Embed this edge list in your program as a string
and parse it (each line is `<node>-<node> <weight>`):

```
A-B 7
A-C 9
A-F 14
B-C 10
B-D 15
C-D 11
C-F 2
D-E 6
E-F 9
G-H 1
```

For each query, in this order: A→E, E→A, B→F, A→A, A→G, D→Z, G→H, print
either `<from> -> <to>: <cost> via <path>` where `<path>` is the nodes of a
cheapest path joined with ` > ` (for example `A -> B: 7 via A > B`), or
`<from> -> <to>: unreachable` when there is no path (including when a node
does not appear in the graph). A route from a node to itself costs 0 and its
path is just that node. Each query here has exactly one cheapest path.
