//! Close a layer only when a set of witnesses coincides with an exhaustive
//! upper bound, in physical coordinates. Never assume an opening prefix
//! can finish or a reverse candidate can be built.
use super::super::super::hydra_muse::encode_four;
use super::*;

// A lower bound lifted by two rows needs a way to bypass the 2L terminal.
// Verify the bridge for every possible first lock, using the actual moves.
// Thereafter both the floor and the lock ceiling have moved up two rows.
fn bridge(g: &Graph, first: &[u64]) {
    let mut children = Vec::new();
    let mut witnessed = Vec::new();
    let pair = |i: usize| (3u64 | (3 << 10)) << (2 * i);
    for well in 0..5 {
        let mut floor = 0;
        for x in (0..5).filter(|&x| x != well) {
            children.clear();
            g.children(floor, 3, &mut children); // O
            floor |= pair(x);
            assert!(children.contains(&floor));
        }
        let mut tops = Vec::new();
        for p in 0..7 {
            g.children(floor, p, &mut tops);
        }
        for &b in first {
            let before = floor | (b << 20);
            if tops.contains(&before) {
                children.clear();
                g.children(before, 3, &mut children);
                if children.contains(&lift(b)) {
                    witnessed.push(b);
                }
            }
        }
    }
    witnessed.sort_unstable();
    witnessed.dedup();
    assert_eq!(witnessed, first);
}

fn lift(b: u64) -> u64 {
    (b << 20) | low(2)
}

// Only physical edges define this bound. In particular the third ply
// expands the *entire* second ply, not just confirmed live witnesses.
fn forward(g: &Graph, roots: &[u64], c: u8) -> Vec<u64> {
    let mut output = Vec::new();
    let mut children = Vec::new();
    for &b in roots {
        children.clear();
        for p in 0..7 {
            g.children(b, p, &mut children);
        }
        output.extend(children.iter().copied().filter(|&v| cleared(v) == c));
    }
    output.sort_unstable();
    output.dedup();
    output
}

impl Job {
    fn close_equal(&self, id: Cell, lower: &[u64], upper: &[u64]) {
        assert_eq!(id.kind, LIVE);
        if self.done(id) || lower != upper {
            return;
        }
        let rank = self.space(id);
        assert!(lower.windows(2).all(|w| w[0] < w[1]));
        let mut indices = Vec::with_capacity(lower.len());
        for &b in lower {
            assert_eq!(b >> 60, 0);
            assert_eq!(b.count_ones() as usize, 4 * id.k);
            assert_eq!(cleared(b) as usize, id.c);
            let i = rank.index(b >> (10 * id.c)).expect("unranked witness");
            assert_eq!(rank.board(i), b >> (10 * id.c));
            indices.push(i);
        }
        indices.sort_unstable();
        self.compute(id, |w| {
            let a = indices.partition_point(|&i| i < w.first);
            let z = indices.partition_point(|&i| i < w.end);
            for &i in &indices[a..z] {
                w.mark(i);
            }
        });
        let mut verified = Vec::with_capacity(lower.len());
        self.scan(id, |d| verified.extend(d.boards()));
        verified.sort_unstable();
        assert!(verified == lower, "incomplete witness output {}", id.key());
        eprintln!("WITNESS {} live={}", id.key(), verified.len());
    }

    pub(super) fn seed_verified(&self) {
        if self.g.height != 6 {
            return;
        }
        assert!(self.g.first);
        let mut layers = projection::project(&Graph::new(4, true), self.workers);
        projection::sort_layers(&mut layers, self.workers);
        {
            let keys: Vec<_> = layers.iter().flatten().copied().collect();
            assert_eq!(keys.len(), 15_185_706);
            assert_eq!(
                digest(&encode_four(&keys, true)),
                "fd73c4088b8a51742bd1a1653336bec994a504bd673be921a86068785bf512fd"
            );
        }
        bridge(&self.g, &layers[1]);
        let one = forward(&self.g, &[0], 0);
        let two = forward(&self.g, &one, 0);
        self.close_equal(Cell::live(1, 0), &layers[1], &one);
        self.close_equal(Cell::live(2, 0), &layers[2], &two);
        let opening = Cell::live(3, 1);
        let rank = self.space(opening);
        let mut three = forward(&self.g, &two, 1);
        three.retain(|&b| rank.index(b >> 10).is_some());
        let lower: Vec<_> = layers[3]
            .iter()
            .copied()
            .filter(|&b| cleared(b) == 1)
            .collect();
        self.close_equal(opening, &lower, &three);

        let mut last = Vec::new();
        self.g.parents(low(6), |p| {
            assert!(cleared(p) >= 2);
            last.push(p);
            false
        });
        last.sort_unstable();
        last.dedup();
        for k in (11..=14).rev() {
            for c in (if k == 14 { 1 } else { 2 })..=4 * k / 10 {
                let id = Cell::live(k, c);
                let back = Cell::back(k, c);
                if self.done(id) || !self.done(back) {
                    continue;
                }
                let lower: Vec<_> = layers[k - 5]
                    .iter()
                    .copied()
                    .map(lift)
                    .filter(|&b| cleared(b) as usize == c)
                    .collect();
                // A count mismatch is enough to skip a large layer.
                // A match still requires exact equality with all its keys.
                let count: usize = self
                    .index(back)
                    .lines()
                    .skip(1)
                    .map(|line| line.split('\t').nth(1).unwrap().parse::<usize>().unwrap())
                    .sum();
                if count != lower.len() {
                    continue;
                }
                let mut upper = Vec::with_capacity(count);
                self.scan(back, |d| upper.extend(d.boards()));
                upper.sort_unstable();
                if k == 14 {
                    let direct: Vec<_> = last
                        .iter()
                        .copied()
                        .filter(|&b| cleared(b) as usize == c)
                        .collect();
                    assert_eq!(upper, direct);
                }
                self.close_equal(id, &lower, &upper);
            }
        }
    }
}
