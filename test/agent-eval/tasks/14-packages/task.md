Build a small multi-package Petal project in this directory, with this layout:

- `libs/geom/` is a Petal **package** named `geom`. It exports an enum
  `Shape` with the variants `circle(r)`, `rect(w, h)` and `triangle(a, b, c)`,
  and two functions, `area(shape)` and `perimeter(shape)`, both returning
  floats (a triangle's area by Heron's formula).
- `app/` is a Petal project that depends on the `geom` package through its
  project manifest, by path. `app/main.ptl` imports it by package name, as
  `import geom` (not with a relative file path), and uses it as `geom.Shape`,
  `geom.area` and `geom.perimeter`.

`petal run app/main.ptl` must print, for these shapes in this order:

| label | shape |
|---|---|
| unit circle | circle of radius 1 |
| plate | circle of radius 2.5 |
| door | rect 2 by 7 |
| tile | rect 3 by 3 |
| sail | triangle 3, 4, 5 |
| wedge | triangle 7, 8, 9 |

one line each as `<label>: area <area>, perimeter <perimeter>` with both
numbers to exactly 3 decimal places, then `total area: <sum of areas, 3
decimals>`. Use π = 3.141592653589793.

Other Petal files that `import geom` will be placed in `app/` and run from
there, so the dependency must resolve for any file in `app/`.
