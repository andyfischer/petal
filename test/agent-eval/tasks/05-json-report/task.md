Write `main.ptl`, a Petal program that reads this JSON document (embed it in
the program as a string) and prints a JSON report.

```json
{"orders": [
  {"id": "A1", "customer": "Ruth", "items": [{"sku": "pen", "qty": 3, "price": 1.5}, {"sku": "pad", "qty": 1, "price": 4.0}]},
  {"id": "A2", "customer": "Sam", "items": [{"sku": "ink", "qty": 2, "price": 7.25}]},
  {"id": "A3", "customer": "Ruth", "items": [{"sku": "pen", "qty": 10, "price": 1.5}], "coupon": "TEN"},
  {"id": "A4", "customer": "Tao", "items": []},
  {"id": "A5", "customer": "Sam", "items": [{"sku": "pad", "qty": 2, "price": 4.0}, {"sku": "pen", "qty": 1, "price": 1.5}], "coupon": "TEN"},
  {"id": "A6", "customer": "Uma", "items": [{"sku": "ink", "qty": 1, "price": 7.25}], "status": "cancelled"}
]}
```

Parse the document with Petal's JSON support (do not hand-write a JSON
parser). Note that some orders have fields others lack. Skip orders whose
`status` is `"cancelled"`. An order's total is the sum of `qty * price` over
its items, less 10% when its `coupon` is `"TEN"`.

Print exactly one line: a JSON object
`{"customers": [...], "grand_total": <number>}` where `customers` has one
object per customer with at least one non-cancelled order, sorted by total
descending, each with the fields `name`, `total` (rounded to 2 decimal
places), `orders` (the number of non-cancelled orders) and `skus` (the
distinct SKUs they ordered, sorted alphabetically). `grand_total` is the sum
of all customer totals, rounded to 2 places. Produce the JSON with Petal's
JSON support too. Whitespace and key order in the output do not matter.
