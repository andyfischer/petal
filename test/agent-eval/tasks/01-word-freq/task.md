Write `main.ptl`, a Petal program that counts word frequencies in this text
(put the text in your program as a string; there is no input file):

```
The quick brown fox jumps over the lazy dog. The dog sleeps; the fox runs!
A fox, a dog, and a cat: the cat watches the fox and the dog.
Quick thinking keeps the fox ahead -- but the dog is patient, and patience wins.
```

A word is a maximal run of the letters a-z, compared case-insensitively
(lowercase everything). Print the 5 most frequent words, most frequent first,
ties broken alphabetically, one per line as `word: count`. Then print one more
line, `unique: N`, where N is the number of distinct words.

`petal run main.ptl` must print exactly those 6 lines.
