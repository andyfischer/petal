Write a Petal module `inventory.ptl` for a simple stock inventory. Inventories
are immutable values: every operation returns a new inventory and leaves the
one it was given unchanged. It exports (makes public):

- `new_inventory()` — an empty inventory.
- `add(inv, item, qty)` — `item` is a string; adds `qty` units. Returns `nil`
  if `qty` is not positive.
- `remove(inv, item, qty)` — takes `qty` units away. Returns `nil` if `qty` is
  not positive or the inventory holds fewer than `qty` units of `item`.
  An item whose count reaches 0 is no longer held.
- `count(inv, item)` — units held of `item` (0 if none).
- `total(inv)` — units held over all items.
- `report(inv)` — one line per held item, sorted by item name, as
  `<item> x<count>`, joined with newlines (no trailing newline; `""` when
  empty).
- `history(inv)` — a list of strings, one per successful `add`/`remove` that
  produced this inventory, oldest first, as `"+<qty> <item>"` or
  `"-<qty> <item>"`.

Another file in the same directory will `import ./inventory` and call these.
Also write at least three Petal tests for the module (Petal has a built-in way
to write and run tests) and make sure they pass.
