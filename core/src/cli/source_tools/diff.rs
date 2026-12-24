//! The unified diff the source tools print.

/// A unified diff of two texts (`gofmt -d`), 3 lines of context. `label`
/// says what the second text is (`formatted`).
pub(super) fn unified_diff(name: &str, a: &str, b: &str, label: &str) -> String {
    let a: Vec<&str> = a.lines().collect();
    let b: Vec<&str> = b.lines().collect();
    let ops = myers(&a, &b);
    const CONTEXT: usize = 3;

    let mut out = format!("--- {name}\n+++ {name} ({label})\n");
    // Each change wants CONTEXT lines either side; overlapping windows merge.
    let mut hunks: Vec<(usize, usize)> = Vec::new();
    for (c, op) in ops.iter().enumerate() {
        if matches!(op, Op::Equal(..)) {
            continue;
        }
        let (s, e) = (c.saturating_sub(CONTEXT), (c + CONTEXT + 1).min(ops.len()));
        match hunks.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => hunks.push((s, e)),
        }
    }
    for (start, end) in hunks {
        let (a0, b0) = ops[start].positions();
        let a_len = ops[start..end]
            .iter()
            .filter(|o| !matches!(o, Op::Insert(..)))
            .count();
        let b_len = ops[start..end]
            .iter()
            .filter(|o| !matches!(o, Op::Delete(..)))
            .count();
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            a0 + 1,
            a_len,
            b0 + 1,
            b_len
        ));
        for op in &ops[start..end] {
            match *op {
                Op::Equal(ai, _) => out.push_str(&format!(" {}\n", a[ai])),
                Op::Delete(ai, _) => out.push_str(&format!("-{}\n", a[ai])),
                Op::Insert(_, bi) => out.push_str(&format!("+{}\n", b[bi])),
            }
        }
    }
    out
}

/// One line of an edit script, carrying the (a, b) line positions it sits at.
#[derive(Clone, Copy)]
enum Op {
    Equal(usize, usize),
    Delete(usize, usize),
    Insert(usize, usize),
}

impl Op {
    fn positions(self) -> (usize, usize) {
        match self {
            Op::Equal(a, b) | Op::Delete(a, b) | Op::Insert(a, b) => (a, b),
        }
    }
}

/// Myers' O(ND) shortest edit script. Formatting diffs are small, so D is too.
fn myers(a: &[&str], b: &[&str]) -> Vec<Op> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let offset = max as isize;
    let mut v = vec![0isize; 2 * max + 2];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    'outer: for d in 0..=max as isize {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let idx = (k + offset) as usize;
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                break 'outer;
            }
            k += 2;
        }
    }
    // Walk the trace back from (n, m).
    let mut ops = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (0..trace.len() as isize).rev() {
        let v = &trace[d as usize];
        let k = x - y;
        let idx = (k + offset) as usize;
        let prev_k = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = if d == 0 {
            0
        } else {
            v[(prev_k + offset) as usize]
        };
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            ops.push(Op::Equal(x as usize, y as usize));
        }
        if d > 0 {
            if x == prev_x {
                y -= 1;
                ops.push(Op::Insert(x as usize, y as usize));
            } else {
                x -= 1;
                ops.push(Op::Delete(x as usize, y as usize));
            }
        }
    }
    ops.reverse();
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_shows_changed_lines_with_context() {
        let a = "a\nb\nc\nd\n";
        let b = "a\nB\nc\nd\n";
        assert_eq!(
            unified_diff("f", a, b, "formatted"),
            "--- f\n+++ f (formatted)\n@@ -1,4 +1,4 @@\n a\n-b\n+B\n c\n d\n"
        );
    }

    #[test]
    fn diff_of_equal_texts_is_just_the_header() {
        assert_eq!(
            unified_diff("f", "x\n", "x\n", "formatted"),
            "--- f\n+++ f (formatted)\n"
        );
    }

    #[test]
    fn diff_handles_deleted_blank_lines() {
        let a = "a\n\n\nb\n";
        let b = "a\n\nb\n";
        let d = unified_diff("f", a, b, "formatted");
        assert!(d.contains("-\n"), "{d}");
        assert_eq!(d.matches("\n-").count(), 1, "{d}");
    }
}
