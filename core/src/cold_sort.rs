//! Stable sorting for code where size matters more than speed.
//!
//! Every `slice::sort*` call compiles its own copy of the standard library's
//! driftsort, about 7 KB at `opt-level = 3`. The compiler sorts some sixty
//! different types, nearly all short lists sorted once per compile, which came
//! to 400 KB of a wasm build. These methods sort a list of indices instead,
//! through one shared, type-erased routine, then move the elements into
//! place. The result is the same as the stable `sort*` of the same name.
//!
//! Use the standard methods for anything sorted per frame or on a script's
//! behalf.

use std::cmp::Ordering;

pub trait ColdSort<T> {
    /// As `slice::sort`.
    fn cold_sort(&mut self)
    where
        T: Ord;
    /// As `slice::sort_by`.
    fn cold_sort_by(&mut self, compare: impl FnMut(&T, &T) -> Ordering);
    /// As `slice::sort_by_key`.
    fn cold_sort_by_key<K: Ord>(&mut self, key: impl FnMut(&T) -> K);
}

impl<T> ColdSort<T> for [T] {
    fn cold_sort(&mut self)
    where
        T: Ord,
    {
        self.cold_sort_by(T::cmp);
    }

    fn cold_sort_by(&mut self, mut compare: impl FnMut(&T, &T) -> Ordering) {
        let mut order = sorted_order(self.len(), &mut |a, b| compare(&self[a], &self[b]));
        // `order[i]` is the index of the element that belongs at `i`: follow
        // each cycle once, marking a settled place by pointing it at itself.
        for start in 0..order.len() {
            let mut at = start;
            loop {
                let from = std::mem::replace(&mut order[at], at);
                if from == start {
                    break;
                }
                self.swap(at, from);
                at = from;
            }
        }
    }

    fn cold_sort_by_key<K: Ord>(&mut self, mut key: impl FnMut(&T) -> K) {
        self.cold_sort_by(|a, b| key(a).cmp(&key(b)));
    }
}

/// The indices `0..len` in the order `compare` puts them.
#[inline(never)]
fn sorted_order(len: usize, compare: &mut dyn FnMut(usize, usize) -> Ordering) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    order.sort_by(|&a, &b| compare(a, b));
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_as_the_standard_stable_sort_does() {
        let mut seed = 7u64;
        for len in 0..60 {
            let items: Vec<(u64, usize, String)> = (0..len)
                .map(|i| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    ((seed >> 40) % 9, i, format!("s{}", (seed >> 33) % 20))
                })
                .collect();
            let (mut want, mut got) = (items.clone(), items.clone());
            want.sort_by_key(|t| t.0);
            got.cold_sort_by_key(|t| t.0);
            assert_eq!(got, want);
            let (mut want, mut got) = (items.clone(), items.clone());
            want.sort_by(|a, b| b.2.cmp(&a.2));
            got.cold_sort_by(|a, b| b.2.cmp(&a.2));
            assert_eq!(got, want);
            let (mut want, mut got) = (items.clone(), items);
            want.sort();
            got.cold_sort();
            assert_eq!(got, want);
        }
    }
}
