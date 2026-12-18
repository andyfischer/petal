# JSX-like Elements

Petal supports a JSX-style element syntax for building tree-shaped data,
which a host walks to produce its output: `petal-web-html` renders the tree as
DOM.

```petal
let page = <div class="root">
    <h1>Hello, {name}</h1>
    <ul>
        <li>one</li>
        <li>two</li>
    </ul>
</div>
```

- Attributes are `name={expr}` or `name="string"`. A quoted value
  interpolates like any other string, so `id="{key}_box"` is
  `id={"{key}_box"}`; one with no `{…}` hole is a literal. A bare `name` is
  `name={true}`, as in JSX (`<video muted />`). A name can be a keyword, as a
  record key can (`<video in={2.0} />`).
- An open tag can put its attributes on separate lines:

  ```petal
  let clip = <video
      src="media/beach.mp4"
      start={0.5}
      muted
  />
  ```

- Text between tags is treated as a string child. Whitespace follows React's
  rule: text on one line is kept as written; text over several lines loses
  the whitespace at each line break, drops blank lines, and joins what is
  left with single spaces. Space beside a `{hole}` or a tag on the same line
  stays, so `Hello, {name}` keeps its space. A line break in the text
  is therefore not a child; write `<br />` (or `{"\n"}`) where one should be.
- Self-closing tags use `<Tag />`.
- `{expr}` embeds a Petal expression as a child.
- A comment in the children is a hole that holds nothing else, `{/* … */}`,
  on a line of its own or beside anything. A line whose first non-blank
  characters are `/*` is a comment too. A line that starts with `#` is
  **text**, not a comment (`# of items`), unlike everywhere else in Petal.
  A line that starts with `//` is still read as a comment, but that spelling
  is deprecated (`petal migrate` rewrites it to `{/* … */}`); text
  that really starts a line with `//` is written `{"//"}`. A `/*` or `//`
  comment line inside a run of text drops out as if it were not there, so
  the lines around it still join with one space.

  ```petal
  let card = <group>
      {/* the photo */}
      <image src="a.png" />
      /* the caption,
         set in the brand font */
      <text>Summer {/* TODO: year */} sale</text>
  </group>
  ```

Elements are runtime values of type `element`, with the fields `tag` (a
string), `props` (a record of the attributes, in order) and `children` (a
list).

An element literal whose attributes and children are literals is a
static value too, so a config-style file can hold a
tree of elements that a host reads without running the program and edits in
place: a path step `.name` names an attribute (`items[0].start`), set, added
and removed like a record field.
