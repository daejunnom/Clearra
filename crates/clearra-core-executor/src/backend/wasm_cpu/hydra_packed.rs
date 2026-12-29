//! Exact, resident parent membership by source block. No fingerprint or
//! traversal ordinal is a physical key. A compact directory retains all
//! parts of a block, including blocks split by the encoder's CHUNK limit.
use super::*;

const BUCKET: usize = 1 << 14;
enum Page {
    Dense(Vec<u64>),
    Sparse { offsets: Vec<u32>, low: Vec<u16> },
}
impl Page {
    fn has(&self, offset: usize) -> bool {
        match self {
            Self::Dense(bits) => bits[offset / 64] & (1 << (offset % 64)) != 0,
            Self::Sparse { offsets, low } => {
                let i = offset / BUCKET;
                low[offsets[i] as usize..offsets[i + 1] as usize]
                    .binary_search(&((offset % BUCKET) as u16))
                    .is_ok()
            }
        }
    }
}
struct Block<'a> {
    parent: Cell,
    start: usize,
    end: usize,
    count: usize,
    lines: Vec<&'a str>,
}
impl Block<'_> {
    fn sparse_bytes(&self) -> usize {
        self.count * 2 + 4 * ((self.end - self.start).div_ceil(BUCKET) + 1)
    }
    fn dense_bytes(&self) -> usize {
        (self.end - self.start).div_ceil(64) * 8
    }
    fn cost(&self) -> usize {
        self.dense_bytes().min(self.sparse_bytes()) + std::mem::size_of::<Option<Page>>()
    }
    fn load(&self, job: &Job, rank: &Space<'_>) -> Page {
        let n = self.end - self.start;
        let visit = |f: &mut dyn FnMut(usize)| {
            for &line in &self.lines {
                let d = job.parent_shard(self.parent, line);
                for key in d.boards() {
                    let at = rank.index(key >> (10 * self.parent.c)).unwrap();
                    assert!((self.start..self.end).contains(&at));
                    f(at - self.start);
                }
            }
        };
        if self.dense_bytes() <= self.sparse_bytes() {
            let mut bits = vec![0u64; n.div_ceil(64)];
            visit(&mut |at| bits[at / 64] |= 1 << (at % 64));
            Page::Dense(bits)
        } else {
            // Never retain a vector of full keys. The temporary u32 sort
            // is bounded by one sparse block (< 2^20 entries) per worker.
            let mut ranks = Vec::with_capacity(self.count);
            visit(&mut |at| ranks.push(at as u32));
            ranks.sort_unstable();
            assert_eq!(ranks.len(), self.count);
            let mut offsets = vec![0u32; n.div_ceil(BUCKET) + 1];
            let mut low = Vec::with_capacity(self.count);
            for i in ranks {
                offsets[i as usize / BUCKET + 1] += 1;
                low.push((i as usize % BUCKET) as u16);
            }
            for i in 1..offsets.len() {
                offsets[i] += offsets[i - 1];
            }
            Page::Sparse { offsets, low }
        }
    }
}
struct Layer<'a> {
    old: usize,
    rank: Space<'a>,
    index: Vec<u32>,
}

struct Layout<'a> {
    layers: Vec<Layer<'a>>,
    blocks: Vec<Block<'a>>,
    width: usize,
}
impl<'a> Layout<'a> {
    fn new(job: &'a Job, sources: &'a [(Cell, String)]) -> Self {
        let width = BLOCK.min(job.window);
        let mut layers = Vec::new();
        let mut blocks: Vec<Block<'a>> = Vec::new();
        for (parent, body) in sources {
            let rank = job.space(*parent);
            let mut index = vec![u32::MAX; rank.len().div_ceil(width)];
            for line in body.lines().skip(1) {
                let (start, end) = job.shard_bounds(*parent, line);
                assert_eq!(start % width, 0);
                assert_eq!(end, (start + width).min(rank.len()));
                let slot = &mut index[start / width];
                if *slot == u32::MAX {
                    *slot = u32::try_from(blocks.len()).unwrap();
                    blocks.push(Block {
                        parent: *parent,
                        start,
                        end,
                        count: 0,
                        lines: Vec::new(),
                    });
                }
                let b = &mut blocks[*slot as usize];
                b.count += line.split('\t').nth(1).unwrap().parse::<usize>().unwrap();
                assert!(b.count <= end - start);
                b.lines.push(line);
            }
            layers.push(Layer {
                old: parent.c,
                rank,
                index,
            });
        }
        Self {
            layers,
            blocks,
            width,
        }
    }

    fn load(&self, job: &Job, range: std::ops::Range<usize>) -> Resident<'_> {
        let items = &self.blocks[range.clone()];
        let mut pages: Vec<_> = (0..items.len()).map(|_| None).collect();
        let pending = Mutex::new(items.iter().zip(&mut pages));
        std::thread::scope(|scope| {
            for _ in 0..job.workers.min(items.len()) {
                scope.spawn(|| loop {
                    let Some((block, out)) = pending.lock().unwrap().next() else {
                        break;
                    };
                    let layer = self
                        .layers
                        .iter()
                        .find(|l| l.old == block.parent.c)
                        .unwrap();
                    *out = Some(block.load(job, &layer.rank));
                });
            }
        });
        let mask = items.iter().fold(0usize, |v, b| v | (1 << b.parent.c));
        Resident {
            layout: self,
            base: range.start,
            pages,
            mask,
        }
    }
}
struct Resident<'a> {
    layout: &'a Layout<'a>,
    base: usize,
    pages: Vec<Option<Page>>,
    mask: usize,
}
impl Resident<'_> {
    fn admits(&self, job: &Job, b: u64) -> bool {
        for layer in &self.layout.layers {
            if self.mask & (1 << layer.old) == 0 {
                continue;
            }
            if job.g.predecessors_for(
                b,
                |old| old as usize == layer.old,
                |p, _, lock| {
                    let Some(i) = layer.rank.index(p >> (10 * layer.old)) else {
                        return false;
                    };
                    let page = layer.index[i / self.layout.width] as usize;
                    self.pages
                        .get(page.wrapping_sub(self.base))
                        .is_some_and(|v| v.as_ref().unwrap().has(i % self.layout.width))
                        && lock.reachable(&job.g, p)
                },
            ) {
                return true;
            }
        }
        false
    }
}

// The per-file enumeration is deterministic. Keep one bit per actual
// candidate while successive parent panels contribute disjoint evidence.
// Always reopen through checked(), including the final rank conversion.
struct Pending<'a> {
    line: &'a str,
    first: usize,
    accepted: Vec<u64>,
}
impl Pending<'_> {
    fn visit(
        &mut self,
        job: &Job,
        candidates: Cell,
        panel: &Resident<'_>,
        memo: &mut Option<SupportTable>,
    ) {
        let d = job.checked(candidates, self.line);
        job.link_visits.fetch_add(d.fields(), Ordering::Relaxed);
        for (i, b) in d.boards().enumerate() {
            let mask = 1 << (i % 64);
            let slot = &mut self.accepted[i / 64];
            if *slot & mask == 0
                && (panel.admits(job, b) || memo.as_mut().is_some_and(|m| job.zero_parent(b, m)))
            {
                *slot |= mask;
            }
        }
    }
}

impl Job {
    pub(super) fn packed_join(&self, id: Cell, parents: &[Cell], zero: bool, limit: usize) -> bool {
        // Limits are ranks (bits). The old route remains available when
        // even the directory or one selected block cannot fit.
        let budget = limit / 8;
        let width = BLOCK.min(self.window);
        let directory = parents
            .iter()
            .map(|&p| self.space(p).len().div_ceil(width) * 4)
            .sum::<usize>();
        if directory >= budget {
            return false;
        }
        let sources: Vec<_> = parents.iter().map(|&p| (p, self.index(p))).collect();
        let layout = Layout::new(self, &sources);
        let need = layout.blocks.iter().map(Block::cost).sum::<usize>();
        let rank = self.space(id);
        let candidates = Cell::back(id.k, id.c);
        if need + directory <= budget {
            eprintln!(
                "RESIDENT blocks={} bytes={} budget={budget}",
                layout.blocks.len(),
                need + directory
            );
            let panel = layout.load(self, 0..layout.blocks.len());
            self.compute(id, |w| {
                self.scan_range(candidates, w.first, w.end, |d| {
                    self.link_visits.fetch_add(d.fields(), Ordering::Relaxed);
                    self.work(
                        &d,
                        || zero.then(SupportTable::new),
                        |memo, b| {
                            if panel.admits(self, b)
                                || memo.as_mut().is_some_and(|m| self.zero_parent(b, m))
                            {
                                let at = rank.index(b >> (10 * id.c)).unwrap();
                                if w.slot(at).is_some() {
                                    w.mark(at)
                                }
                            }
                        },
                    );
                });
            });
            return true;
        }

        // Transpose the loops only when there is room for at least one
        // complete window of ordinal bits. Never split a stored shard.
        let source = self.index(candidates);
        let mut groups = Vec::new();
        let mut max_bytes = 0usize;
        let mut count = 0usize;
        let mut previous = None;
        for line in source.lines().skip(1) {
            let (start, end) = self.shard_bounds(candidates, line);
            let first = start / self.window * self.window;
            assert!(previous.is_none_or(|prev| prev <= first));
            assert!(end <= first + self.window);
            if previous != Some(first) {
                count = 0;
                previous = Some(first);
            }
            let size = line
                .split('\t')
                .nth(1)
                .unwrap()
                .parse::<usize>()
                .unwrap()
                .div_ceil(64);
            count += size * 8;
            max_bytes = max_bytes.max(count);
            groups.push((first, line, size));
        }
        // If all candidate flags fit in one third, load each source block
        // exactly once. Otherwise keep more room for the larger parent set.
        let all_marks = groups.iter().map(|r| 8 * r.2).sum::<usize>();
        let marks = if all_marks <= budget / 3 {
            all_marks
        } else {
            (budget / 8).max(max_bytes)
        };
        if directory + marks >= budget {
            return false;
        }
        let capacity = budget - directory - marks;
        let mut ranges = Vec::new();
        let mut used = 0;
        let mut first = 0;
        for (i, b) in layout.blocks.iter().enumerate() {
            let n = b.cost();
            if n > capacity {
                return false;
            }
            if n + used > capacity {
                ranges.push(first..i);
                first = i;
                used = 0;
            }
            used += n;
        }
        ranges.push(first..layout.blocks.len());
        // Don't exchange a short projected scan for more full passes.
        let old_passes = parents
            .iter()
            .map(|&p| self.space(p).len().div_ceil(limit))
            .sum::<usize>();
        if ranges.len() >= old_passes {
            return false;
        }
        eprintln!(
            "TRANSPOSE blocks={} panels={} marks={marks} payload={need} budget={budget}",
            layout.blocks.len(),
            ranges.len()
        );
        let mut pending: Vec<Pending<'_>> = Vec::new();
        let mut until = 0usize;
        self.compute(id, |w| {
            if w.first >= until {
                pending.clear();
                let start = groups.partition_point(|&(x, _, _)| x < w.first);
                let mut pos = start;
                let mut bytes = 0;
                while pos < groups.len() {
                    let at = groups[pos].0;
                    let end = pos + groups[pos..].partition_point(|&(x, _, _)| x == at);
                    let add = groups[pos..end].iter().map(|r| 8 * r.2).sum::<usize>();
                    if bytes + add > marks {
                        break;
                    }
                    bytes += add;
                    pos = end;
                }
                until = groups.get(pos).map_or(rank.len(), |r| r.0);
                assert!(until > w.first);
                for &(first, line, size) in &groups[start..pos] {
                    pending.push(Pending {
                        line,
                        first,
                        accepted: vec![0; size],
                    });
                }
                if !pending.is_empty() {
                    for (i, range) in ranges.iter().enumerate() {
                        let panel = layout.load(self, range.clone());
                        let check_zero = zero && i + 1 == ranges.len();
                        let next = Mutex::new(pending.iter_mut());
                        std::thread::scope(|s| {
                            for _ in 0..self.workers.min(pos - start) {
                                s.spawn(|| {
                                    let mut memo = check_zero.then(SupportTable::new);
                                    loop {
                                        let Some(row) = next.lock().unwrap().next() else {
                                            break;
                                        };
                                        row.visit(self, candidates, &panel, &mut memo);
                                    }
                                });
                            }
                        });
                    }
                }
            }
            // Count rank reconstruction as a real candidate traversal too.
            let lo = pending.partition_point(|r| r.first < w.first);
            let hi = pending.partition_point(|r| r.first <= w.first);
            let next = Mutex::new(pending[lo..hi].iter());
            std::thread::scope(|s| {
                for _ in 0..self.workers.min(hi - lo) {
                    s.spawn(|| loop {
                        let Some(row) = next.lock().unwrap().next() else {
                            break;
                        };
                        if row.accepted.iter().all(|&bits| bits == 0) {
                            continue;
                        }
                        let d = self.checked(candidates, row.line);
                        self.link_visits.fetch_add(d.fields(), Ordering::Relaxed);
                        for (i, b) in d.boards().enumerate() {
                            if row.accepted[i / 64] & (1 << (i % 64)) != 0 {
                                w.mark(rank.index(b >> (10 * id.c)).unwrap());
                            }
                        }
                    });
                }
            });
        });
        true
    }
}
