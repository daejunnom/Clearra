//! Same-clear reverse transitions on a fixed left strip. Removing an
//! unobstructed tile on one side does not change a cell on the other.
//! Use the *parent* classes, including at a change of rank layout.
use super::super::super::reachability::vertical_shadow;
use super::*;

#[derive(Default)]
pub(super) struct Batch {
    left: Vec<u64>,
    right: Vec<(usize, u64)>,
    suffix: Vec<(u64, usize, usize)>,
    unions: Vec<(usize, u64)>,
}

// Group a few adjacent marks before crossing the shared atomic boundary.
// Unsorted words and split windows are legal. OR is idempotent.
fn mark(w: &Window, out: &mut Vec<(usize, u64)>, i: usize) {
    let j = i.wrapping_sub(w.first);
    if j >= w.end - w.first {
        return;
    }
    let word = j / 64;
    let mask = 1 << (j % 64);
    if let Some((_, bits)) = out.last_mut().filter(|(p, _)| *p == word) {
        *bits |= mask;
    } else {
        out.push((word, mask));
    }
}
fn flush(w: &Window, out: &mut Vec<(usize, u64)>) {
    for (i, bits) in out.drain(..) {
        let slot = &w.bits[i];
        if slot.load(Ordering::Relaxed) & bits != bits {
            slot.fetch_or(bits, Ordering::Relaxed);
        }
    }
}

#[inline]
fn accepts(active: u64, c: u8, grouped: bool, m: usize, n: usize) -> bool {
    if c == 0 {
        return !projection::isolated(active);
    }
    compact_rows(active) && (!grouped || c != 1 || m & n & boundary::first_clear_rows(active) != 0)
}

impl Batch {
    fn merge(&mut self, rank: &Space<'_>, w: &Window, c: u8, weight: usize) {
        if self.suffix.is_empty() {
            return;
        }
        let grouped = rank.grouped();
        for &left in &self.left {
            let Some(m) = rank.left_class(left) else {
                continue;
            };
            let mut prior = usize::MAX;
            let mut base = None;
            for &(right, n, ordinal) in &self.suffix {
                if n != prior {
                    prior = n;
                    base = rank.left_base(left, weight, n);
                }
                if let Some(start) = base {
                    if accepts(left | right, c, grouped, m, n) {
                        mark(w, &mut self.unions, start + ordinal);
                    }
                }
            }
            flush(w, &mut self.unions);
        }
        self.suffix.clear();
    }
    pub(super) fn expand(
        &mut self,
        route: &Route<'_>,
        prefix: u64,
        boards: impl Iterator<Item = u64>,
        w: &Window,
        tiles: &mut Vec<(usize, u64)>,
        take: &mut impl FnMut(u64, u8, Lock<'_>) -> bool,
    ) {
        let recipe = route.recipes[0];
        let c = recipe.old;
        let shift = 10 * c;
        let left = (prefix & LEFT) >> shift;
        let above = vertical_shadow(prefix, 10) >> 10;
        self.left.clear();
        self.right.clear();
        for (kind, sites) in tiles.iter_mut() {
            let shape = &route.g.shapes[*kind];
            // Anchors in columns 5..9 are entirely right of the cut.
            let right = *sites & !LEFT;
            if right != 0 {
                self.right.push((*kind, right));
                *sites &= LEFT;
            }
            let mut possible = *sites;
            while possible != 0 {
                let pos = possible.trailing_zeros();
                possible &= possible - 1;
                let tile = shape.mask << pos;
                if tile & !LEFT != 0 {
                    continue;
                }
                let top = tile & !(tile >> 10);
                if above & top != 0 {
                    continue;
                }
                // Route::project already checked containment and support
                // for a left-only lock. Keep a direct proof here as well.
                let parent = prefix ^ tile;
                debug_assert_eq!(prefix & tile, tile);
                debug_assert!(tile & FLOOR != 0 || (tile >> 10) & parent != 0);
                self.left.push((parent & LEFT) >> shift);
                *sites &= !(1 << pos);
            }
        }
        tiles.retain(|&(_, s)| s != 0);
        let rank = &route.rank;
        let mut weight = 0;
        let mut right_class_base = [None; 64];
        let mut queried = 0u64;
        let m = rank.left_class(left);
        for b in boards {
            if route.g.first && c != 0 && (b >> shift).count_ones() == 4 {
                continue;
            }
            let right = (b & !LEFT) >> shift;
            if !self.left.is_empty() {
                if let Some((n, t)) = rank.right_tag(right) {
                    weight = n;
                    let (class, ordinal) = rank.right_class(n, t);
                    self.suffix.push((right, class, ordinal));
                    if self.suffix.len() == 128 {
                        self.merge(rank, w, c, n)
                    }
                }
            }
            // Reuse the left rank for every right-only direct lock.
            // Occluded poses still require the complete ordered kick test.
            if let Some(m) = m {
                let above = vertical_shadow(b, 10) >> 10;
                for &(kind, anchors) in &self.right {
                    let shape = &route.g.shapes[kind];
                    let mut sites = shape.contained(anchors, b);
                    while sites != 0 {
                        let pos = sites.trailing_zeros();
                        sites &= sites - 1;
                        let tile = shape.mask << pos;
                        let p = b ^ tile;
                        if tile & FLOOR == 0 && (tile >> 10) & p == 0 {
                            continue;
                        }
                        if above & (tile & !(tile >> 10)) != 0 {
                            take(
                                p,
                                c,
                                Lock {
                                    shape,
                                    anchor: pos,
                                    obstructed: true,
                                },
                            );
                            continue;
                        }
                        let active = p >> shift;
                        let Some((n, t)) = rank.right_tag(active) else {
                            continue;
                        };
                        let (class, ordinal) = rank.right_class(n, t);
                        if queried & (1 << class) == 0 {
                            queried |= 1 << class;
                            right_class_base[class] = rank.left_base(left, n, class);
                        }
                        if let Some(base) = right_class_base[class] {
                            if accepts(active, c, rank.grouped(), m, class) {
                                mark(w, &mut self.unions, base + ordinal);
                            }
                        }
                    }
                }
            }
            if self.unions.len() >= 256 {
                flush(w, &mut self.unions);
            }
            // Crossing and obstructed left locks retain the scalar path.
            if !tiles.is_empty() {
                route.g.undo_tiles(b, recipe, tiles, &mut *take);
            }
        }
        self.merge(rank, w, c, weight);
        flush(w, &mut self.unions);
    }
}

// This reference applies exactly the scalar preimage predicates, even
// for parent windows which start in the middle of a common left strip.
fn expand_job(route: &Route<'_>, d: &Dag, w: &Window, c: usize, workers: usize) {
    let prefixes = Mutex::new(d.board_prefixes(route.bits));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                let iter = std::iter::from_fn(|| prefixes.lock().unwrap().next());
                route.visit_prefixes(d, w, iter, |p, _, lock| {
                    if (c == 0 && projection::isolated(p)) || (c > 0 && !compact_rows(p)) {
                        return false;
                    }
                    let i = if c == 1 {
                        route.rank.first_clear_index(p >> 10)
                    } else {
                        route.rank.index(p >> (10 * c))
                    };
                    if let Some(at) = i {
                        if w.slot(at).is_some() && !w.has(at) && lock.reachable(route.g, p) {
                            w.mark(at);
                        }
                    }
                    false
                });
            });
        }
    });
}

#[test]
fn both_halves_agree_with_scalar_at_window_boundaries() {
    let g = Graph::new(4, true);
    for domain in [Domain::new(&g, 1), Domain::filtered(&g, 1)] {
        for (k, c) in [(3, 0), (4, 0), (4, 1), (6, 1), (7, 2)] {
            let source = domain.space(k + 1, c);
            let mut route = Route::new(&g, domain.space(k, c), c, c);
            let mut words: Vec<_> = (0..source.len())
                .step_by(source.len().div_ceil(4096).max(1))
                .map(|i| (source.board(i) << (10 * c)) | low(c as u8))
                .filter(|&b| (c..4).all(|y| (b >> (10 * y)) & FLOOR != FLOOR))
                .map(|b| route.order.word(b))
                .collect();
            words.sort_unstable();
            assert!(!words.is_empty());
            let d = Dag::decode(
                &route
                    .order
                    .encode_sorted(k + 1, true, PROVISIONAL_SUFFIX, words),
            );
            let width = route.rank.len().div_ceil(64 * 3) * 64;
            for first in (0..route.rank.len()).step_by(width) {
                let end = (first + width).min(route.rank.len());
                let reference = Window::new(first, end);
                let actual = Window::new(first, end);
                route.sets = false;
                expand_job(&route, &d, &reference, c, 1);
                route.sets = true;
                expand_job(&route, &d, &actual, c, 2);
                for (x, y) in reference.bits.iter().zip(&actual.bits) {
                    assert_eq!(
                        x.load(Ordering::Relaxed),
                        y.load(Ordering::Relaxed),
                        "k={k} c={c}"
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "supervised 6L comparison with a fixed set of 4L witnesses on a raised floor"]
fn hydra_six_set_benchmark() {
    let (workers, _) = membership::config();
    let g = Graph::new(6, true);
    let domain = Domain::adaptive(&g, workers);
    let mut route = Route::new(&g, domain.space(10, 2), 2, 2);
    let mut layers = projection::project(&Graph::new(4, true), workers);
    let mut words: Vec<_> = layers[6]
        .drain(..)
        .filter(|&b| cleared(b) == 0)
        .map(|b| route.order.word((b << 20) | low(2)))
        .collect();
    drop(layers);
    words.sort_unstable();
    let d = Dag::decode(
        &route
            .order
            .encode_sorted(11, true, PROVISIONAL_SUFFIX, words),
    );
    let mut baseline = None;
    for sets in [false, true, true, false] {
        route.sets = sets;
        let w = Window::new(0, route.rank.len());
        let start = Instant::now();
        expand_job(&route, &d, &w, 2, workers);
        let elapsed = start.elapsed();
        eprintln!(
            "SET_TEST batch={sets} workers={workers} input={} output={} elapsed_ms={}",
            d.fields(),
            w.pop(),
            elapsed.as_millis()
        );
        if let Some(ref bits) = baseline {
            let bits: &Window = bits;
            assert!(bits
                .bits
                .iter()
                .zip(&w.bits)
                .all(|(x, y)| x.load(Ordering::Relaxed) == y.load(Ordering::Relaxed)));
        } else {
            baseline = Some(w);
        }
    }
}
