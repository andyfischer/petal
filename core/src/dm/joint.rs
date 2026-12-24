//! Joint solving: several literals moved together until every goal holds
//! (`petal solve`; docs/features/direct-manipulation.md, "Several numbers at
//! once").
//!
//! The subsets of [`super::rank`] are solved by a few Gauss-Newton steps from
//! the code as written, which is what a drag needs and all that one or two
//! literals usually take. Goals that only hold when four numbers have moved a
//! long way need more: a step control that survives curvature, and other
//! starting points when the nearest valley has no answer in it.
//!
//! - `joint_sets` picks which literals to try together: as many as there are
//!   independent goals, ranked by what the linear answer would cost, then a
//!   few larger sets, at most [`JointOptions::max_set`].
//! - `descend` is damped least squares (Levenberg-Marquardt) on one set, with
//!   the Jacobian measured again at every point it accepts.
//! - [`SolveCtx::solve_joint`] runs it from the code as written for every set,
//!   then from perturbed starts, until an answer is found or the budget is
//!   spent.
//!
//! Every point is a speculative run, so nothing here is trusted that was not
//! executed, and a run that raises (an `assert`) is a point not taken.

use crate::cold_sort::ColdSort;
use crate::dm::jacobian::ColumnQuality;
use crate::dm::lever::TermLever;
use crate::dm::observe::{EmitKey, Observable};
use crate::dm::rank::weighted_collateral;
use crate::dm::solve::{GoalRow, Solution, SolveCtx, goal_step, max_error, solve_dense};
use crate::dm::spec::SpecRun;

/// How hard [`SolveCtx::solve_joint`] tries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointOptions {
    /// Runs it may make, on top of what the request spent before.
    pub max_runs: usize,
    /// The most literals moved together.
    pub max_set: usize,
    /// Seeds the perturbed starts.
    pub seed: u64,
}

impl Default for JointOptions {
    fn default() -> Self {
        JointOptions { max_runs: 20_000, max_set: 8, seed: 0 }
    }
}

/// Sets tried from the code as written.
const SETS: usize = 8;
/// Accepted steps of one descent.
const MAX_STEPS: usize = 40;
/// Random points looked at before each restart; the best is descended from.
const SAMPLES: usize = 12;
/// Restarts in a row that came no closer, after which the goals are taken to
/// be out of reach.
const HOPELESS: usize = 40;
/// Restarts after the first that found an answer, looking for a smaller one.
const EXTRA_STARTS: usize = 6;
/// A descent stops once every goal is within this much of its tolerance, so
/// that rounding the literals has room.
const DONE: f64 = 0.1;
/// Answers returned.
const ANSWERS: usize = 3;

/// xorshift64*: the starts must be the same on every machine and run.
struct Rng(u64);

impl Rng {
    /// Uniform in `[-1, 1)`.
    fn signed(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let bits = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        bits as f64 / (1u64 << 52) as f64 - 1.0
    }
}

/// Where a descent is.
struct Point {
    values: Vec<f64>,
    run: Option<SpecRun>,
    rows: Vec<Option<f64>>,
    cost: f64,
}

/// A set of columns, where its descent ended, and the steps it took.
struct Attempt {
    cols: Vec<usize>,
    at: Point,
    steps: usize,
}

/// The rank of `m` (rows × cols) once every row and column has unit size:
/// goals in different units and literals of different sizes count alike.
fn scaled_rank(m: &[Vec<f64>]) -> usize {
    let mut rows: Vec<Vec<f64>> = m.to_vec();
    let cols = rows.first().map_or(0, Vec::len);
    for _ in 0..3 {
        for r in rows.iter_mut() {
            let n = r.iter().map(|x| x * x).sum::<f64>().sqrt();
            if n > 0.0 {
                r.iter_mut().for_each(|x| *x /= n);
            }
        }
        for c in 0..cols {
            let n = rows.iter().map(|r| r[c] * r[c]).sum::<f64>().sqrt();
            if n > 0.0 {
                rows.iter_mut().for_each(|r| r[c] /= n);
            }
        }
    }
    let mut rank = 0;
    let mut used = vec![false; cols];
    while rank < rows.len() {
        // Full pivoting: the largest entry left.
        let mut best = (0.0, 0, 0);
        for (i, r) in rows.iter().enumerate().skip(rank) {
            for (c, x) in r.iter().enumerate() {
                if !used[c] && x.abs() > best.0 {
                    best = (x.abs(), i, c);
                }
            }
        }
        // Measured derivatives are good to about four digits.
        if best.0 < 1e-3 {
            break;
        }
        let (_, i, c) = best;
        rows.swap(i, rank);
        used[c] = true;
        let pivot = rows[rank].clone();
        for r in rows.iter_mut().skip(rank + 1) {
            let f = r[c] / pivot[c];
            r.iter_mut().zip(&pivot).for_each(|(x, p)| *x -= f * p);
        }
        rank += 1;
    }
    rank
}

/// Every `m`-subset of `0..n`, in order, handed to `f`.
fn for_combinations(n: usize, m: usize, f: &mut dyn FnMut(&[usize])) {
    if m == 0 || m > n {
        return;
    }
    let mut idx: Vec<usize> = (0..m).collect();
    loop {
        f(&idx);
        let mut i = m;
        while i > 0 && idx[i - 1] == n - m + i - 1 {
            i -= 1;
        }
        if i == 0 {
            return;
        }
        idx[i - 1] += 1;
        for j in i..m {
            idx[j] = idx[j - 1] + 1;
        }
    }
}

impl<L: TermLever> SolveCtx<'_, L> {
    /// The size a change of column `c` is measured against: the literal
    /// itself, or for one written `0` the move that would do the goals' work.
    fn joint_scale(&self, c: usize) -> f64 {
        let v = self.base_value(c).abs();
        if v > 0.0 {
            return v;
        }
        let gr = self.jac.goal_rows;
        let want = self.goal_distance();
        let pull: f64 = (0..gr).map(|g| self.jac.get(g, c).powi(2)).sum::<f64>().sqrt();
        if pull > 0.0 && want > 0.0 { (want / pull).clamp(1e-3, 1e6) } else { 1.0 }
    }

    /// How far the baseline is from the goals.
    fn goal_distance(&self) -> f64 {
        self.goals.iter().zip(&self.base_rows).map(|(g, v)| g.residual(*v).powi(2)).sum::<f64>().sqrt()
    }

    /// What moving `cols` to `values` does to the code: each literal's change
    /// relative to its size, by its weight; changing a sign costs extra.
    fn change_cost(&self, cols: &[usize], values: &[f64]) -> f64 {
        cols.iter()
            .zip(values)
            .map(|(&c, &v)| {
                let old = self.base_value(c);
                if v == old {
                    return 0.0;
                }
                let flip = if old != 0.0 && v * old <= 0.0 { 2.0 } else { 0.0 };
                self.weights[c] * (0.25 + ((v - old).abs() / self.joint_scale(c)).min(10.0) + flip)
            })
            .sum()
    }

    /// The sets of columns to move together, best first.
    fn joint_sets(&self, usable: &[bool], max_set: usize) -> Vec<Vec<usize>> {
        let gr = self.jac.goal_rows;
        let in_tol = |g: usize, c: usize| self.jac.get(g, c) / self.goals[g].tolerance;
        let pull = |c: usize| -> f64 {
            let n: f64 = (0..gr).map(|g| in_tol(g, c).powi(2)).sum::<f64>().sqrt();
            n * self.joint_scale(c) / self.weights[c]
        };
        let mut cols: Vec<usize> = (0..self.jac.params.len()).filter(|&c| usable[c] && pull(c) > 0.0).collect();
        cols.cold_sort_by(|&a, &b| pull(b).total_cmp(&pull(a)).then(a.cmp(&b)));
        if cols.is_empty() {
            return Vec::new();
        }
        // The goals a set has to satisfy: what asks for a change, and every
        // equality (a kept value is one).
        let asks: Vec<usize> = (0..gr)
            .filter(|&g| self.goals[g].range.is_none() || self.goals[g].active(self.base_rows[g]))
            .collect();
        let block = |set: &[usize]| -> Vec<Vec<f64>> {
            asks.iter().map(|&g| set.iter().map(|&c| in_tol(g, c) * self.joint_scale(c)).collect()).collect()
        };
        let need = scaled_rank(&block(&cols)).clamp(1, max_set);
        // Few enough to look at every combination.
        let top = match need {
            1 => 64,
            2 => 40,
            3 => 20,
            4 => 16,
            5 => 14,
            _ => 12,
        };
        let pool: Vec<usize> = cols.iter().copied().take(top).collect();
        let distance = self.goal_distance();
        let others: Vec<Option<EmitKey>> = self.jac.rows[gr..]
            .iter()
            .map(|o| match o {
                Observable::EmitArg { key, .. } | Observable::EmitValue { key, .. } => Some(*key),
                _ => None,
            })
            .collect();
        let mut scored: Vec<(f64, Vec<usize>)> = Vec::new();
        for_combinations(pool.len(), need, &mut |idx| {
            let set: Vec<usize> = idx.iter().map(|&i| pool[i]).collect();
            let full = scaled_rank(&block(&set)) >= need;
            let jg: Vec<Vec<f64>> = (0..gr).map(|g| set.iter().map(|&c| self.jac.get(g, c)).collect()).collect();
            let cost: Vec<f64> = set.iter().map(|&c| self.weights[c] / self.joint_scale(c)).collect();
            let delta = goal_step(self.goals, &self.base_rows[..gr], &jg, &[], &cost);
            let values: Vec<f64> = set.iter().zip(&delta).map(|(&c, &d)| self.base_value(c) + d).collect();
            // How many other things the linear answer moves.
            let moves: Vec<Option<f64>> = (gr..self.jac.rows.len())
                .map(|r| Some(set.iter().zip(&delta).map(|(&c, &d)| self.jac.get(r, c) * d).sum()))
                .collect();
            let other = weighted_collateral(&others, &moves, &[distance], self.collateral_weights);
            let mut score = self.change_cost(&set, &values) + 2.0 * (1.0 + other.shapes + other.excess).ln();
            if !full {
                score += 1e3;
            }
            scored.push((score, set));
        });
        scored.cold_sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sets: Vec<Vec<usize>> = Vec::new();
        let mut push = |mut set: Vec<usize>| {
            set.cold_sort();
            if !set.is_empty() && !sets.contains(&set) {
                sets.push(set);
            }
        };
        for (_, s) in scored.iter().take(SETS - 3) {
            push(s.clone());
        }
        // Larger sets: the best one with the strongest columns it lacks, for
        // goals that need more room than their count says.
        let best = scored.first().map(|s| s.1.clone()).unwrap_or_default();
        for extra in [1, 2, max_set] {
            let mut s = best.clone();
            s.extend(cols.iter().copied().filter(|c| !best.contains(c)).take(extra));
            s.truncate(max_set);
            push(s);
        }
        sets
    }

    /// `Σ (w · miss / τ)²`: what a descent makes smaller. Infinite for a run
    /// that raised or lost a goal.
    fn joint_cost(&self, run: &SpecRun, rows: &[Option<f64>]) -> f64 {
        if !run.ok() {
            return f64::INFINITY;
        }
        self.goals
            .iter()
            .zip(rows)
            .map(|(g, v)| match v {
                Some(v) if v.is_finite() => (g.weight * g.residual(Some(*v)) / g.tolerance).powi(2),
                _ => f64::INFINITY,
            })
            .sum()
    }

    /// Run `cols` at `values`; `None` when the budget is spent.
    fn point_at(&mut self, cols: &[usize], values: Vec<f64>) -> Option<Point> {
        let run = self.run_at(cols, &values)?;
        let rows = self.read_rows(&run);
        let cost = self.joint_cost(&run, &rows);
        Some(Point { values, run: Some(run), rows, cost })
    }

    fn base_point(&self, cols: &[usize]) -> Point {
        let rows = self.base_rows.clone();
        let cost = self.joint_cost(self.session.baseline(), &rows);
        Point { values: cols.iter().map(|&c| self.base_value(c)).collect(), run: None, rows, cost }
    }

    fn error_at(&self, p: &Point) -> f64 {
        if p.cost.is_finite() { max_error(self.goals, &p.rows[..self.jac.goal_rows]) } else { f64::INFINITY }
    }

    /// Column `c` only takes whole or stepped values.
    fn stepped(&self, c: usize) -> bool {
        self.bounds[c].int || self.bounds[c].step.is_some()
    }

    /// The goal rows' derivatives at `p` (goals × cols), one run a column.
    /// `None` when the budget ran out.
    fn goal_jacobian(&mut self, cols: &[usize], p: &Point) -> Option<Vec<Vec<f64>>> {
        let mut j = vec![vec![0.0; cols.len()]; self.jac.goal_rows];
        for (i, &c) in cols.iter().enumerate() {
            // The step the column was measured with at the baseline is known
            // to show a movement; a smooth one takes a finer step first.
            let wide = self.jac.step[c].abs().max(1e-9);
            let sizes = match self.jac.quality[c] {
                _ if self.stepped(c) => {
                    let least = self.bounds[c].step.unwrap_or(1.0);
                    [wide.max(least), 4.0 * wide.max(least)]
                }
                ColumnQuality::Step { secant_h } => [secant_h.abs().max(wide), 4.0 * secant_h.abs().max(wide)],
                _ => [1e-6 * self.joint_scale(c), wide],
            };
            'sizes: for size in sizes {
                for h in [size, -size] {
                    let mut at = p.values.clone();
                    at[i] = self.bounds[c].project(at[i] + h);
                    let moved = at[i] - p.values[i];
                    if moved == 0.0 {
                        continue;
                    }
                    let q = self.point_at(cols, at)?;
                    if !q.cost.is_finite() {
                        continue;
                    }
                    let mut any = false;
                    for (g, row) in j.iter_mut().enumerate() {
                        if let (Some(a), Some(b)) = (q.rows[g], p.rows[g]) {
                            row[i] = (a - b) / moved;
                            any |= a != b;
                        }
                    }
                    if any {
                        break 'sizes;
                    }
                    break;
                }
            }
        }
        Some(j)
    }

    /// The damped step from `p`: `(JᵀJ + λ diag) δ = Jᵀ r` in units of each
    /// literal's size. `fixed` literals have a move already; the rest make up
    /// for it. A range that holds joins when the step would break it.
    fn damped_step(
        &self,
        cols: &[usize],
        p: &Point,
        j: &[Vec<f64>],
        lambda: f64,
        fixed: &[Option<f64>],
    ) -> Vec<f64> {
        let goals: &[GoalRow] = self.goals;
        let scale: Vec<f64> = cols.iter().map(|&c| self.joint_scale(c)).collect();
        let free: Vec<usize> = (0..cols.len()).filter(|&i| fixed[i].is_none()).collect();
        let k = free.len();
        let mut delta: Vec<f64> = fixed.iter().map(|f| f.unwrap_or(0.0)).collect();
        if k == 0 {
            return delta;
        }
        let shift = |g: usize| -> f64 { fixed.iter().zip(&j[g]).map(|(f, d)| f.unwrap_or(0.0) * d).sum() };
        let mut aim: Vec<Option<f64>> =
            goals.iter().zip(&p.rows).map(|(g, v)| g.active(*v).then(|| g.residual(*v))).collect();
        for _ in 0..=goals.len().min(4) {
            let mut a = vec![0.0; k * k];
            let mut b = vec![0.0; k];
            for (g, want) in aim.iter().enumerate() {
                let Some(want) = want else { continue };
                let w = goals[g].weight / goals[g].tolerance;
                let r = (want - shift(g)) * w;
                let row: Vec<f64> = free.iter().map(|&i| j[g][i] * scale[i] * w).collect();
                for x in 0..k {
                    b[x] += row[x] * r;
                    for y in 0..k {
                        a[x * k + y] += row[x] * row[y];
                    }
                }
            }
            let top = (0..k).map(|x| a[x * k + x]).fold(0.0f64, f64::max);
            if top == 0.0 {
                return delta;
            }
            for x in 0..k {
                let d = a[x * k + x];
                a[x * k + x] += lambda * d.max(1e-6 * top) + 1e-12 * top;
            }
            let Some(u) = solve_dense(a, b, k) else { return delta };
            // No literal moves by more than its own size in one step.
            let longest = u.iter().fold(0.0f64, |m, x| m.max(x.abs()));
            let cut = if longest > 1.0 { 1.0 / longest } else { 1.0 };
            for (x, &i) in free.iter().enumerate() {
                delta[i] = u[x] * scale[i] * cut;
            }
            let mut joined = false;
            for (g, goal) in goals.iter().enumerate() {
                let (None, Some(v)) = (aim[g], p.rows[g]) else { continue };
                let then = v + delta.iter().zip(&j[g]).map(|(d, x)| d * x).sum::<f64>();
                if !goal.holds(then) {
                    aim[g] = Some(goal.aim(then) - v);
                    joined = true;
                }
            }
            if !joined {
                break;
            }
        }
        delta
    }

    /// Levenberg-Marquardt from `start` over `cols`. Stops when every goal
    /// holds with room to spare, when no step helps, or when the budget is
    /// spent.
    fn descend(&mut self, cols: &[usize], start: Point) -> Attempt {
        let mut p = start;
        let mut lambda = 1e-3;
        let mut steps = 0;
        let mut slow = 0;
        let stepped: Vec<bool> = cols.iter().map(|&c| self.stepped(c)).collect();
        let mixed = stepped.contains(&true) && stepped.contains(&false);
        'steps: while steps < MAX_STEPS && slow < 4 && self.error_at(&p) > DONE {
            let Some(j) = self.goal_jacobian(cols, &p) else { break };
            let mut accepted = None;
            while accepted.is_none() && lambda < 1e8 {
                let mut d = self.damped_step(cols, &p, &j, lambda, &vec![None; cols.len()]);
                let mut next = self.project(cols, &p.values, &d, 1.0);
                if mixed {
                    // The whole numbers take their rounded move, and the
                    // others answer for the difference.
                    let fixed: Vec<Option<f64>> =
                        (0..cols.len()).map(|i| stepped[i].then(|| next[i] - p.values[i])).collect();
                    d = self.damped_step(cols, &p, &j, lambda, &fixed);
                    next = self.project(cols, &p.values, &d, 1.0);
                }
                if next == p.values {
                    break;
                }
                let Some(q) = self.point_at(cols, next) else { break 'steps };
                if q.cost < p.cost {
                    accepted = Some(q);
                    lambda = (lambda / 8.0).max(1e-9);
                } else {
                    lambda = (lambda * 6.0).max(1e-6);
                }
            }
            let Some(q) = accepted else { break };
            steps += 1;
            slow = if q.cost > p.cost * 0.98 { slow + 1 } else { 0 };
            p = q;
        }
        Attempt { cols: cols.to_vec(), at: p, steps }
    }

    /// A start away from the code as written: `reach` is how far, 1 being
    /// about a factor of three either way.
    fn scattered(&self, cols: &[usize], reach: f64, rng: &mut Rng) -> Vec<f64> {
        cols.iter()
            .map(|&c| {
                let (old, b) = (self.base_value(c), &self.bounds[c]);
                let u = rng.signed();
                let v = match (b.min, b.max) {
                    (Some(lo), Some(hi)) if reach >= 1.0 => lo + (hi - lo) * 0.5 * (u + 1.0),
                    _ if old == 0.0 => self.joint_scale(c) * reach * u,
                    _ => old * (1.1 * reach * u).exp(),
                };
                b.project(v)
            })
            .collect()
    }

    /// The best of a few random starts, descended from. `None` when none of
    /// them runs.
    fn restart(&mut self, cols: &[usize], reach: f64, rng: &mut Rng) -> Option<Attempt> {
        let mut best: Option<Point> = None;
        for _ in 0..SAMPLES {
            let values = self.scattered(cols, reach, rng);
            let Some(q) = self.point_at(cols, values) else { break };
            if best.as_ref().is_none_or(|b| q.cost < b.cost) {
                best = Some(q);
            }
        }
        let start = best.filter(|b| b.cost.is_finite())?;
        Some(self.descend(cols, start))
    }

    /// Put literals back one at a time, least changed first, as long as the
    /// others can still meet every goal.
    fn thin_out(&mut self, found: Attempt) -> Attempt {
        let mut now = found;
        let mut order: Vec<(f64, usize)> = now
            .cols
            .iter()
            .zip(&now.at.values)
            .map(|(&c, &v)| ((v - self.base_value(c)).abs() / self.joint_scale(c), c))
            .collect();
        order.cold_sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, c) in order {
            if now.cols.len() == 1 {
                break;
            }
            let (cols, values): (Vec<usize>, Vec<f64>) =
                now.cols.iter().zip(&now.at.values).filter(|(x, _)| **x != c).map(|(&x, &v)| (x, v)).unzip();
            let Some(start) = self.point_at(&cols, values) else { break };
            let fewer = self.descend(&cols, start);
            if self.error_at(&fewer.at) <= 1.0 {
                now = Attempt { steps: now.steps + fewer.steps, ..fewer };
            }
        }
        now
    }

    fn solution_of(&mut self, a: Attempt) -> Solution {
        let max_error = self.error_at(&a.at);
        let local = if max_error <= 1.0 { self.goal_jacobian(&a.cols, &a.at) } else { None };
        let local = local.unwrap_or_else(|| {
            let mut l = self.jac.local(&a.cols);
            l.truncate(self.jac.goal_rows);
            l
        });
        let Point { values, run, rows, .. } = a.at;
        Solution { cols: a.cols, values, run, rows, max_error, iterations: a.steps, local }
    }

    /// Move several of the `usable` columns together until every goal holds.
    /// Returns the answers found, the least change to the code first; or,
    /// when there are none, the attempt that came closest.
    pub fn solve_joint(&mut self, usable: &[bool], opts: &JointOptions) -> Vec<Solution> {
        let mut found: Vec<Attempt> = Vec::new();
        let mut missed: Vec<Attempt> = Vec::new();
        for cols in self.joint_sets(usable, opts.max_set.max(1)) {
            if !self.budget.has_room() || found.len() >= ANSWERS {
                break;
            }
            let start = self.base_point(&cols);
            let a = self.descend(&cols, start);
            self.note_attempt("from the code as written", &a);
            if self.error_at(&a.at) <= 1.0 { found.push(a) } else { missed.push(a) }
        }
        if found.is_empty() {
            self.search(opts, &mut found, &mut missed);
        }
        let mut out: Vec<Attempt> = if found.is_empty() {
            missed.into_iter().min_by(|a, b| a.at.cost.total_cmp(&b.at.cost)).into_iter().collect()
        } else {
            found.into_iter().map(|a| self.thin_out(a)).collect()
        };
        out.cold_sort_by(|a, b| {
            self.change_cost(&a.cols, &a.at.values).total_cmp(&self.change_cost(&b.cols, &b.at.values))
        });
        out.retain(|a| a.at.run.is_some());
        out.into_iter().map(|a| self.solution_of(a)).collect()
    }

    /// Other starts: the sets that came closest in turn, reaching further
    /// each round; once one answers, a few more of that set in case a smaller
    /// change answers too.
    fn search(&mut self, opts: &JointOptions, found: &mut Vec<Attempt>, missed: &mut Vec<Attempt>) {
        missed.cold_sort_by(|a, b| a.at.cost.total_cmp(&b.at.cost));
        let sets: Vec<Vec<usize>> = missed.iter().take(4).map(|a| a.cols.clone()).collect();
        if sets.is_empty() {
            return;
        }
        let mut rng = Rng((opts.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5EED_1234_ABCD_0001) | 1);
        let mut extra = 0;
        let mut stuck = 0;
        for round in 0.. {
            if found.is_empty() && stuck >= HOPELESS {
                return;
            }
            if !self.budget.has_room() {
                self.budget.note_stop();
                self.budget_exhausted = found.is_empty();
                return;
            }
            if !found.is_empty() {
                extra += 1;
                if extra > EXTRA_STARTS || found.len() >= ANSWERS {
                    return;
                }
            }
            let cols = found.first().map_or(&sets[round % sets.len()], |f| &f.cols).clone();
            let reach = [0.3, 0.7, 1.2, 2.0][(round / sets.len()) % 4];
            stuck += 1;
            let Some(a) = self.restart(&cols, reach, &mut rng) else { continue };
            self.note_attempt(&format!("restart {}", round + 1), &a);
            if self.error_at(&a.at) <= 1.0 {
                found.push(a);
            } else if missed.iter().all(|m| a.at.cost < m.at.cost) {
                if missed.iter().all(|m| a.at.cost < 0.98 * m.at.cost) {
                    stuck = 0;
                }
                missed.push(a);
            }
        }
    }

    fn note_attempt(&mut self, what: &str, a: &Attempt) {
        let (used, err) = (self.budget.used, self.error_at(&a.at));
        if let Some(log) = self.log.as_deref_mut() {
            log.push(format!(
                "together, {what}: {} literal(s) → {:?}, error {err:.3} ({} step(s); {used} runs so far)",
                a.cols.len(),
                a.at.values,
                a.steps
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_ignores_units() {
        // The second row is the first in another unit; the third is new.
        let m = vec![vec![1.0, 2.0, 0.0], vec![1e-6, 2e-6, 0.0], vec![0.0, 0.0, 1e5]];
        assert_eq!(scaled_rank(&m), 2);
        assert_eq!(scaled_rank(&[vec![0.0, 0.0]]), 0);
    }

    #[test]
    fn combinations_are_all_there() {
        let mut n = 0;
        for_combinations(6, 4, &mut |_| n += 1);
        assert_eq!(n, 15);
    }

    #[test]
    fn starts_repeat() {
        let (mut a, mut b) = (Rng(7), Rng(7));
        for _ in 0..100 {
            let x = a.signed();
            assert!((-1.0..1.0).contains(&x));
            assert_eq!(x, b.signed());
        }
    }
}
