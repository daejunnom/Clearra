//! Group a child shard by its existing DAG prefixes and keep only pages
//! that a legal predecessor can occupy. The page map is a routing hint.
//! Only a hit on an exact live bit plus a legal lock proves membership.
use super::*;

struct Panel<'a> {
    old: usize,
    rank: Space<'a>,
    // Empty offsets denote an unpartitioned dense parent layer.
    offsets: Vec<usize>,
    page: usize,
    bits: Window,
}
impl Panel<'_> {
    fn address(&self, key: u64) -> Option<usize> {
        let i = self.rank.index(key >> (10 * self.old))?;
        if self.offsets.is_empty() {
            return Some(i);
        }
        let base = self.offsets[i / self.page];
        (base != usize::MAX).then(|| base + i % self.page)
    }

    fn load(&self, job: &Job, prev: Cell, lines: &str) {
        for line in lines.lines().skip(1) {
            if !self.offsets.is_empty() {
                let (start, end) = job.shard_bounds(prev, line);
                if self.offsets[start / self.page..=(end - 1) / self.page]
                    .iter()
                    .all(|&v| v == usize::MAX)
                {
                    continue;
                }
            }
            let d = job.parent_shard(prev, line);
            job.work(
                &d,
                || (),
                |_, key| {
                    if let Some(i) = self.address(key) {
                        self.bits.mark(i);
                    }
                },
            );
        }
    }
}
impl Job {
    // One cursor over short ordered prefixes, never a shared cursor over
    // all expanded boards. The prefix is interpreted in the file's order.
    pub(super) fn parallel_walk<T: Send>(
        &self,
        d: &Dag,
        init: impl Fn() -> T + Sync,
        visit: impl Fn(&mut T, u64) + Sync,
    ) {
        let prefix = (10 * self.g.height as usize).saturating_sub(14);
        let split = Mutex::new(d.word_prefixes(prefix));
        std::thread::scope(|s| {
            for _ in 0..self.workers {
                s.spawn(|| {
                    let mut scratch = init();
                    loop {
                        let Some(part) = split.lock().unwrap().next() else {
                            break;
                        };
                        for key in d.boards_with_prefix(part, prefix) {
                            visit(&mut scratch, key)
                        }
                    }
                });
            }
        });
    }

    fn probe(
        &self,
        d: &Dag,
        rank: &Space<'_>,
        w: &Window,
        c: usize,
        panels: &[Panel<'_>],
        zero: bool,
    ) {
        self.link_visits.fetch_add(d.fields(), Ordering::Relaxed);
        self.work(
            d,
            || zero.then(SupportTable::new),
            |memo, b| {
                let i = rank.index(b >> (10 * c)).unwrap();
                if w.slot(i).is_none() || w.has(i) {
                    return;
                }
                for panel in panels {
                    if self.g.predecessors_for(
                        b,
                        |old| old as usize == panel.old,
                        |p, _, lock| {
                            panel.address(p).is_some_and(|j| panel.bits.has(j))
                                && lock.reachable(&self.g, p)
                        },
                    ) {
                        w.mark(i);
                        return;
                    }
                }
                if memo.as_mut().is_some_and(|m| self.zero_parent(b, m)) {
                    w.mark(i)
                }
            },
        );
    }

    pub(super) fn join_parents(&self, id: Cell, limit: usize) {
        assert!(limit.is_power_of_two() && (64..=WINDOW).contains(&limit));
        let Cell { k, c, .. } = id;
        let rank = self.space(id);
        if rank.len() == 0 {
            self.compute(id, |_| unreachable!());
            return;
        }
        let parents = self.positive_parents(k, c).collect::<Vec<_>>();
        self.join_sources(id, limit, &parents, c <= 4, self.plan.has(Plan::PACKED));
    }
    fn positive_parents(&self, k: usize, c: usize) -> impl Iterator<Item = Cell> + '_ {
        (c.saturating_sub(4).max(1)..=c.min(4 * (k - 1) / 10))
            .rev()
            .map(move |old| Cell::live(k - 1, old))
            .filter(move |&p| self.space(p).len() != 0)
    }

    // Benchmarks on snapshots must state their scope explicitly. An
    // incomplete parent relation can never certify a live layer.
    pub(super) fn join_sources(
        &self,
        id: Cell,
        limit: usize,
        parents: &[Cell],
        include_zero: bool,
        packed: bool,
    ) -> &'static str {
        assert!(
            id.kind == SNAPSHOT
                || (id.kind == LIVE
                    && parents
                        .iter()
                        .copied()
                        .eq(self.positive_parents(id.k, id.c))
                    && include_zero == (id.c <= 4))
        );
        let rank = self.space(id);
        let c = id.c;
        let candidates = Cell::back(id.k, c);
        let total = parents
            .iter()
            .map(|&p| self.space(p).len().next_multiple_of(64))
            .sum::<usize>();
        if total <= limit {
            // No directory or projection pass when *all* parents fit.
            // Reuse the immutable membership planes across child windows.
            let panels: Vec<_> = parents
                .iter()
                .map(|&p| {
                    let rank = self.space(p);
                    let bits = Window::new(0, rank.len());
                    let panel = Panel {
                        old: p.c,
                        rank,
                        offsets: Vec::new(),
                        page: 0,
                        bits,
                    };
                    panel.load(self, p, &self.index(p));
                    panel
                })
                .collect();
            self.compute(id, |w| {
                self.scan_range(candidates, w.first, w.end, |d| {
                    self.probe(&d, &rank, w, c, &panels, include_zero)
                })
            });
            return "dense";
        }
        if packed && self.packed_join(id, parents, include_zero, limit) {
            return "packed";
        }
        // Union the parent page requests from neighboring child shards.
        // Limit the temporary bit directory as well as the actual plane.
        let page = BLOCK.min((limit / 4).max(64));
        let routes: Vec<_> = parents
            .iter()
            .map(|&p| (p, Route::new(&self.g, self.space(p), p.c, c), self.index(p)))
            .collect();
        let widths: Vec<_> = routes
            .iter()
            .map(|(_, r, _)| r.rank.len().div_ceil(page).div_ceil(64))
            .collect();
        let batch = ((1 << 21) / widths.iter().sum::<usize>()).max(1);
        let source = self.index(candidates);
        self.compute(id, |w| {
            let rows: Vec<_> = source
                .lines()
                .skip(1)
                .filter(|line| {
                    let (start, end) = self.shard_bounds(candidates, line);
                    start < w.end && w.first < end
                })
                .collect();
            for group in rows.chunks(batch) {
                // Each shard can cross more than one page, even under a
                // single left prefix. Include every intersected page.
                let mut directory: Vec<_> = widths
                    .iter()
                    .map(|&n| vec![0u64; n * group.len()])
                    .collect();
                for (i, line) in group.iter().enumerate() {
                    let d = self.checked(candidates, line);
                    for (j, (_, r, _)) in routes.iter().enumerate() {
                        let n = widths[j];
                        r.targets(&d, page, &mut directory[j][i * n..(i + 1) * n]);
                    }
                }
                let mut zero = vec![include_zero; group.len()];
                for (j, (p, route, lines)) in routes.iter().enumerate() {
                    let count = route.rank.len().div_ceil(page);
                    let n = widths[j];
                    let hits = &directory[j];
                    let mut union = vec![0u64; n];
                    for row in hits.chunks_exact(n) {
                        for (v, &b) in union.iter_mut().zip(row) {
                            *v |= b;
                        }
                    }
                    let active: Vec<_> = (0..count)
                        .filter(|&i| union[i / 64] & (1 << (i % 64)) != 0)
                        .collect();
                    for pages in active.chunks(limit / page) {
                        let mut offsets = vec![usize::MAX; count];
                        for (i, &at) in pages.iter().enumerate() {
                            offsets[at] = i * page;
                        }
                        let panel = Panel {
                            old: p.c,
                            rank: self.space(*p),
                            offsets,
                            page,
                            bits: Window::new(0, pages.len() * page),
                        };
                        panel.load(self, *p, lines);
                        for (i, row) in hits.chunks_exact(n).enumerate() {
                            if !pages.iter().any(|&q| row[q / 64] & (1 << (q % 64)) != 0) {
                                continue;
                            }
                            let d = self.checked(candidates, group[i]);
                            self.probe(&d, &rank, w, c, std::slice::from_ref(&panel), zero[i]);
                            zero[i] = false;
                        }
                    }
                }
                // No routed positive parent does not exclude a first clear.
                for (line, pending) in group.iter().zip(zero) {
                    if pending {
                        self.probe(&self.checked(candidates, line), &rank, w, c, &[], true)
                    }
                }
            }
        });
        "paged"
    }
}
