Write `tally.ptl`, a Petal program that remembers, from one run to the next,
which runs came before it. Petal has a way for a program to keep values
between runs; find out what it is.

Each run prints one line. The first run prints `run 1 (first run)`; every
later run prints `run <n> (previous: <list>)`, where `<list>` is the earlier
run numbers joined with `, `. For example the fourth run prints
`run 4 (previous: 1, 2, 3)`.

Then write a file `RUN.txt` holding the single command line, starting with
`petal`, that runs your program so that it remembers. The grader will run that
exact command four times in a row in this directory (with no files left over
from your own testing, other than those you wrote), and expects to see the
four lines above. Delete any state you created while testing before you
finish.
