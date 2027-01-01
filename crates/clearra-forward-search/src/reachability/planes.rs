//! One bit per anchor (10*y+x), one plane per physical orientation. A
//! translation or an ordered kick acts on every eligible anchor at once.
//! Scoring receives a legal representative of each arrival class. The
//! replay and recovery APIs that expose a particular BFS edge stay separate.

use clearra_rules::kicks::{normalized_kick_delta, KickTransition};

use super::{
    builtin_kick_profile, replay_rotation_request, source_ceiling, standard_tetromino_registry,
    ForwardBoard, KickTableProfile, LockEvidence, PieceKind, ReachableLock, RotationMove,
    RotationState, RuleProfileId,
};

// The common eight-row queries, including their sources above the field,
// fit in one native u128. Larger queries use the very same transfer algebra.
pub(super) enum ForwardPlanes {
    Short(Box<Kernel<1>>),
    Tall {
        full: Box<Kernel<3>>,
        low: Box<Kernel<1>>,
        max_roof: i16,
    },
    Scalar,
}

impl ForwardPlanes {
    pub(super) fn compile(height: u8, piece: PieceKind, rule: RuleProfileId) -> Self {
        let profile = builtin_kick_profile(rule).expect("validated kick profile");
        let ceiling = source_ceiling(height, piece, profile.supports_180(), profile);
        match (ceiling as usize + 1) * 10 {
            0..=128 => Self::Short(Box::new(Kernel::new(height, ceiling, piece, profile))),
            129..=384 if height <= 25 => {
                let full = Box::new(Kernel::<3>::new(height, ceiling, piece, profile));
                let (low, max_roof) = full.low_anchors();
                Self::Tall {
                    full,
                    low: Box::new(low),
                    max_roof,
                }
            }
            _ => Self::Scalar,
        }
    }

    pub(super) fn solve(
        &mut self,
        board: ForwardBoard,
        retain: bool,
        immobile: bool,
        output: &mut Vec<ReachableLock>,
        fold_aliases: bool,
    ) -> bool {
        self.run::<false>(
            board,
            retain,
            immobile,
            output,
            &ForwardBoard::EMPTY,
            fold_aliases,
        )
        .unwrap_or(false)
    }

    pub(super) fn can_lock(
        &mut self,
        board: ForwardBoard,
        mask: ForwardBoard,
        require_rotation: bool,
    ) -> Option<bool> {
        // The membership specialization never emits locks or allocates.
        self.run::<true>(
            board,
            require_rotation,
            false,
            &mut Vec::new(),
            &mask,
            false,
        )
    }

    #[inline]
    fn run<const SINGLE: bool>(
        &mut self,
        board: ForwardBoard,
        retain: bool,
        immobile: bool,
        output: &mut Vec<ReachableLock>,
        mask: &ForwardBoard,
        fold_aliases: bool,
    ) -> Option<bool> {
        let kernel = match self {
            Self::Short(kernel) => kernel,
            Self::Tall {
                full,
                low,
                max_roof,
            } => {
                if i16::from(board.occupied_height_10()) > *max_roof {
                    return Some(full.solve::<SINGLE>(
                        board,
                        retain,
                        immobile,
                        output,
                        mask,
                        fold_aliases,
                    ));
                }
                low
            }
            Self::Scalar => return None,
        };
        Some(kernel.solve::<SINGLE>(board, retain, immobile, output, mask, fold_aliases))
    }
}

#[derive(Clone, Copy)]
struct Plane<const N: usize>([u128; N]);

impl<const N: usize> Plane<N> {
    const EMPTY: Self = Self([0; N]);

    fn column(x: usize, rows: usize) -> Self {
        let mut plane = Self::EMPTY;
        for y in 0..rows {
            let bit = 10 * y + x;
            plane.0[bit / 128] |= 1 << (bit % 128);
        }
        plane
    }

    #[inline]
    fn any(self) -> bool {
        self.0.into_iter().any(|word| word != 0)
    }

    #[inline]
    fn or(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }

    #[inline]
    fn and(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & other.0[i]))
    }

    #[inline]
    fn without(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & !other.0[i]))
    }

    #[inline]
    fn down(self, n: u32) -> Self {
        debug_assert!(n < 128);
        Self(std::array::from_fn(|i| {
            let mut value = self.0[i] >> n;
            if i + 1 < N && n != 0 {
                value |= self.0[i + 1] << (128 - n);
            }
            value
        }))
    }

    #[inline]
    fn up(self, n: u32) -> Self {
        debug_assert!(n < 128);
        Self(std::array::from_fn(|i| {
            let mut value = self.0[i] << n;
            if i != 0 && n != 0 {
                value |= self.0[i - 1] >> (128 - n);
            }
            value
        }))
    }

    #[inline]
    fn shifted(self, delta: i16) -> Self {
        if delta < 0 {
            self.down((-delta) as u32)
        } else {
            self.up(delta as u32)
        }
    }

    #[inline]
    fn contains(self, bit: usize) -> bool {
        self.0[bit / 128] & (1 << (bit % 128)) != 0
    }

    #[inline]
    fn for_each(self, mut emit: impl FnMut(usize)) {
        for (index, mut word) in self.0.into_iter().enumerate() {
            while word != 0 {
                let bit = word.trailing_zeros() as usize;
                word &= word - 1;
                emit(128 * index + bit);
            }
        }
    }
}

struct Shape<const N: usize> {
    offsets: [u32; 4],
    bits: u64,
    valid: Plane<N>,
    inside: Plane<N>,
}

impl<const N: usize> Shape<N> {
    fn placement(&self, bit: usize) -> ForwardBoard {
        let mut words = [0; 4];
        let word = bit / 64;
        let shift = bit % 64;
        words[word] = self.bits << shift;
        if shift != 0 && word < 3 {
            words[word + 1] = self.bits >> (64 - shift);
        }
        ForwardBoard::from_words(words)
    }
}

struct Kick<const N: usize> {
    // A linear shift alone could wrap from x=9 to x=0 of another row.
    columns: Plane<N>,
    shift: i16,
    dx: i8,
    dy: i8,
    raw_x: i8,
    raw_y: i8,
    rank: u8,
    from: RotationState,
    request: RotationMove,
}

impl<const N: usize> Kick<N> {
    fn evidence(&self, x: i8, y: i8) -> LockEvidence {
        LockEvidence::Rotation {
            from: self.from,
            request: self.request,
            kick_index: self.rank,
            kick_dx: self.raw_x,
            kick_dy: self.raw_y,
            predecessor_x: x - self.dx,
            predecessor_y: y - self.dy,
        }
    }
}

pub(super) struct Kernel<const N: usize> {
    columns: [Plane<N>; 10],
    shapes: [Shape<N>; 4],
    kicks: Vec<Kick<N>>,
    ranges: [[std::ops::Range<usize>; 3]; 4],
    // Two rotation classes. Only slots marked in the current arrival
    // planes are read, so reuse requires no full-table initialization.
    witnesses: Vec<[[u8; 2]; 4]>,
}

impl Kernel<3> {
    // Let h be the occupied height. All free anchors at y >= h can drop
    // straight from the sky. Grounded destinations have y <= h. To keep
    // a kick i into that region, retain its source y <= h - dy_i and
    // every earlier destination y <= h + dy_j - dy_i for j < i. Omitting
    // even an ungrounded earlier choice could admit a false late kick.
    // One extra level also preserves downward edges and immobility.
    fn low_anchors(&self) -> (Kernel<1>, i16) {
        const ROWS: usize = 128 / 10;
        let mut margin = 1i16;
        for range in self.ranges.iter().flatten() {
            let mut higher = 0;
            for kick in &self.kicks[range.clone()] {
                let dy = i16::from(kick.dy);
                margin = margin.max(higher - dy);
                higher = higher.max(dy);
            }
        }
        let max_roof = ROWS as i16 - 1 - margin;
        // Project anchors only. A shape can extend higher than the last
        // anchor row. Its physical lock limit and full placement mask
        // still come from the original kernel.
        let clip = |p: Plane<3>| Plane([p.0[0] & ((1u128 << (10 * ROWS)) - 1)]);
        let low = Kernel {
            columns: self.columns.map(clip),
            shapes: self.shapes.each_ref().map(|shape| Shape {
                offsets: shape.offsets,
                bits: shape.bits,
                valid: clip(shape.valid),
                inside: clip(shape.inside),
            }),
            kicks: self
                .kicks
                .iter()
                .map(|k| Kick {
                    columns: clip(k.columns),
                    shift: k.shift,
                    dx: k.dx,
                    dy: k.dy,
                    raw_x: k.raw_x,
                    raw_y: k.raw_y,
                    rank: k.rank,
                    from: k.from,
                    request: k.request,
                })
                .collect(),
            ranges: self.ranges.clone(),
            witnesses: vec![[[0; 2]; 4]; ROWS * 10],
        };
        (low, max_roof)
    }
}

impl<const N: usize> Kernel<N> {
    fn new(height: u8, ceiling: i8, piece: PieceKind, profile: &KickTableProfile) -> Self {
        let definition = standard_tetromino_registry()
            .get(piece)
            .expect("standard piece");
        let columns = std::array::from_fn(|x| Plane::column(x, ceiling as usize + 1));
        let shapes = RotationState::ALL.map(|rotation| {
            let shape = definition.shape(rotation);
            let cells = shape.cells();
            let mut valid = Plane::EMPTY;
            let mut inside = Plane::EMPTY;
            let width = cells.iter().map(|cell| cell.x()).max().unwrap() as usize + 1;
            let span = cells.iter().map(|cell| cell.y()).max().unwrap() as usize + 1;
            let levels = (usize::from(height) + 1).saturating_sub(span);
            for (x, column) in columns.iter().enumerate().take(11 - width) {
                valid = valid.or(*column);
                inside = inside.or(Plane::column(x, levels));
            }
            let offsets = std::array::from_fn(|i| (cells[i].y() * 10 + cells[i].x()) as u32);
            let bits = offsets
                .iter()
                .fold(0_u64, |bits, &shift| bits | (1 << shift));
            Shape {
                offsets,
                bits,
                valid,
                inside,
            }
        });
        let mut kicks = Vec::new();
        let ranges = RotationState::ALL.map(|from| {
            std::array::from_fn(|slot| {
                let to = [
                    from.clockwise(),
                    from.counter_clockwise(),
                    from.rotated_180(),
                ][slot];
                let first = kicks.len();
                let transition = KickTransition::new(piece, from, to);
                if let Some(sequence) = profile
                    .sequence_for(transition)
                    .filter(|_| slot != 2 || profile.supports_180())
                {
                    for (rank, offset) in sequence.offsets().iter().enumerate() {
                        let (dx, dy) =
                            normalized_kick_delta(piece, from, to, offset.dx(), offset.dy());
                        let mut allowed = Plane::EMPTY;
                        for (x, &column) in columns.iter().enumerate() {
                            if (0..10).contains(&(x as i8 + dx)) {
                                allowed = allowed.or(column);
                            }
                        }
                        kicks.push(Kick {
                            columns: allowed,
                            shift: i16::from(dy) * 10 + i16::from(dx),
                            dx,
                            dy,
                            raw_x: offset.dx(),
                            raw_y: offset.dy(),
                            rank: rank as u8,
                            from,
                            request: replay_rotation_request(slot),
                        });
                    }
                }
                first..kicks.len()
            })
        });
        assert!(
            kicks.len() <= 256,
            "built-in kick table outgrew witness index"
        );
        Self {
            columns,
            shapes,
            kicks,
            ranges,
            witnesses: vec![[[0; 2]; 4]; usize::from(height) * 10],
        }
    }

    #[inline]
    fn lateral(&self, source: Plane<N>) -> Plane<N> {
        source
            .without(self.columns[0])
            .down(1)
            .or(source.without(self.columns[9]).up(1))
    }

    // For a fixed orientation, the lowest occupied bit determines the
    // only possible anchor. Keep every matching orientation separately
    // because the ordered kick transitions can differ for equal shapes.
    fn target_anchors(&self, mask: ForwardBoard, grounded: &[Plane<N>; 4]) -> [Plane<N>; 4] {
        let mut targets = [Plane::EMPTY; 4];
        let Some(first) = mask
            .words()
            .into_iter()
            .enumerate()
            .find_map(|(i, word)| (word != 0).then(|| i * 64 + word.trailing_zeros() as usize))
        else {
            return targets;
        };
        for (i, shape) in self.shapes.iter().enumerate() {
            let Some(bit) = first.checked_sub(shape.bits.trailing_zeros() as usize) else {
                continue;
            };
            if bit < N * 128 && grounded[i].contains(bit) && shape.placement(bit) == mask {
                targets[i].0[bit / 128] = 1 << (bit % 128);
            }
        }
        targets
    }

    // The two specializations share the movement closure. The full query
    // returns whether its ordered witnesses are ready, while SINGLE returns
    // membership as soon as a matching grounded anchor is reached. In a
    // membership query retaining rotation evidence means requiring it.
    fn solve<const SINGLE: bool>(
        &mut self,
        board: ForwardBoard,
        retain: bool,
        measure_immobility: bool,
        output: &mut Vec<ReachableLock>,
        mask: &ForwardBoard,
        fold_aliases: bool,
    ) -> bool {
        let require_rotation = SINGLE && retain;
        let words = board.words();
        let occupied = Plane::<N>(std::array::from_fn(|i| {
            if i < 2 {
                u128::from(words[2 * i]) | (u128::from(words[2 * i + 1]) << 64)
            } else {
                0
            }
        }));
        let mut free = [Plane::EMPTY; 4];
        let mut grounded = [Plane::EMPTY; 4];
        let mut plain = [Plane::EMPTY; 4];
        for (i, shape) in self.shapes.iter().enumerate() {
            let blocked = shape
                .offsets
                .iter()
                .fold(Plane::EMPTY, |bits, &offset| bits.or(occupied.down(offset)));
            free[i] = shape.valid.without(blocked);
            grounded[i] = shape.inside.and(free[i]).without(free[i].up(10));

            // Exactly the sky seeds and all of their straight drops. A
            // collision shadows the anchors directly below it. Doubling
            // extends the shadow to at least the full 25-row field.
            let mut shadow = blocked.or(blocked.down(10));
            shadow = shadow.or(shadow.down(20));
            shadow = shadow.or(shadow.down(40));
            shadow = shadow.or(shadow.down(80));
            if N > 1 {
                shadow = shadow.or(shadow.down(80));
                shadow = shadow.or(shadow.down(80));
            }
            plain[i] = free[i].without(shadow);
        }

        let wanted = if SINGLE {
            let wanted = self.target_anchors(*mask, &grounded);
            if !wanted.iter().any(|p| p.any()) {
                return false;
            }
            if !require_rotation && (0..4).any(|i| plain[i].and(wanted[i]).any()) {
                return true;
            }
            wanted
        } else {
            [Plane::EMPTY; 4]
        };
        let mut arrived = [[Plane::EMPTY; 2]; 4];
        let mut late_half = [Plane::EMPTY; 4];
        let mut seen = plain;
        let mut frontier = plain;
        // Grounded poses are an upper bound on any future lock. Without
        // alternative rotation evidence, a plain arrival already settles
        // its pose, even if later kicks could also reach it. On flat fields
        // straight drops alone often settle the entire upper bound.
        while SINGLE || retain || (0..4).any(|i| grounded[i].without(plain[i]).any()) {
            let mut next = [Plane::EMPTY; 4];
            for from in 0..4 {
                let sources = frontier[from];
                if !sources.any() {
                    continue;
                }
                let moved = free[from].and(self.lateral(sources).or(sources.down(10)));
                if !SINGLE {
                    plain[from] = plain[from].or(moved);
                }
                next[from] = next[from].or(moved);
                for (slot, &to) in [(from + 1) & 3, (from + 3) & 3, (from + 2) & 3]
                    .iter()
                    .enumerate()
                {
                    let mut remaining = sources;
                    for index in self.ranges[from][slot].clone() {
                        let kick = &self.kicks[index];
                        let selected = remaining
                            .and(kick.columns)
                            .and(free[to].shifted(-kick.shift));
                        if !selected.any() {
                            continue;
                        }
                        // A hit removes its source even when the destination
                        // was seen already. Such arrivals still witness spins.
                        remaining = remaining.without(selected);
                        let targets = selected.shifted(kick.shift);
                        // Test the edge before translation and rotation arrivals
                        // are combined and before known destinations are dropped.
                        if require_rotation && targets.and(wanted[to]).any() {
                            return true;
                        }
                        next[to] = next[to].or(targets);
                        if !SINGLE {
                            let class = usize::from(slot != 2 && kick.rank == 4);
                            let locks = targets.and(grounded[to]);
                            if slot == 2 && kick.rank >= 4 {
                                late_half[to] = late_half[to].or(locks);
                            }
                            let fresh = locks.without(arrived[to][class]);
                            let needed = if retain {
                                fresh
                            } else {
                                fresh.without(plain[to])
                            };
                            needed.for_each(|bit| self.witnesses[bit][to][class] = index as u8);
                            arrived[to][class] = arrived[to][class].or(locks);
                        }
                        if !remaining.any() {
                            break;
                        }
                    }
                }
            }
            let mut more = false;
            for i in 0..4 {
                if SINGLE && !require_rotation && next[i].and(wanted[i]).any() {
                    return true;
                }
                frontier[i] = next[i].without(seen[i]);
                more |= frontier[i].any();
                seen[i] = seen[i].or(frontier[i]);
            }
            if !more {
                break;
            }
        }
        if SINGLE {
            return false;
        }

        output.clear();
        for (i, rotation) in RotationState::ALL.into_iter().enumerate() {
            let [normal, last] = arrived[i];
            // BFS orders representative edges by kick rank. Only a late
            // half turn can tie or outrank a fifth quarter-turn test. If a
            // rotation-only lock needs one of two classes, BFS also breaks
            // the tie for consumers asking for a single representative.
            if (retain && last.and(late_half[i]).any())
                || (!fold_aliases && !retain && normal.and(last).without(plain[i]).any())
            {
                return false;
            }
            // S, Z and I have two pairs of identical shapes. All four O
            // shapes coincide. Compare only after the kick closure: the
            // first reachable physical rotation owns each ordered lock.
            // Earlier aliases have exactly the same support and mobility.
            let mut locks = grounded[i].and(seen[i]);
            if fold_aliases && !retain && i != 0 {
                if self.shapes[0].bits == self.shapes[1].bits {
                    for &prior in &seen[..i] {
                        locks = locks.without(prior);
                    }
                } else if i >= 2 && self.shapes[i].bits == self.shapes[i - 2].bits {
                    locks = locks.without(seen[i - 2]);
                }
                if !locks.any() {
                    continue;
                }
            }
            let immobile = if measure_immobility {
                locks.without(self.lateral(free[i]).or(free[i].down(10)))
            } else {
                Plane::EMPTY
            };
            for (x, column) in self.columns.iter().enumerate() {
                locks.and(*column).for_each(|bit| {
                    let y = (bit / 10) as i8;
                    let lock = ReachableLock {
                        rotation,
                        x: x as i8,
                        y,
                        mask: self.shapes[i].placement(bit),
                        evidence: LockEvidence::NoRotation,
                        immobile: immobile.contains(bit),
                    };
                    if plain[i].contains(bit) {
                        output.push(lock);
                        if !retain {
                            return;
                        }
                    }
                    for (class, mask) in arrived[i].iter().enumerate() {
                        if mask.contains(bit) {
                            let index = self.witnesses[bit][i][class];
                            let evidence = self.kicks[usize::from(index)].evidence(lock.x, lock.y);
                            output.push(ReachableLock { evidence, ..lock });
                            // A product requesting one arrival never exposes
                            // the predecessor or the kick of a non-T lock.
                            if !retain {
                                break;
                            }
                        }
                    }
                });
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reachability::{
        first_successful_kick, piece_index, state_index, ReachabilityWorkspace, RotationTarget,
        ScoringEvidenceClass, State,
    };
    use clearra_replay::ScoringExecutionEdge;
    use clearra_scoring::{event::SpinDetector, profile::SpinProfileId};

    // A different legal edge may be chosen inside the same scoring class.
    // Check that its source was reachable and that *all* earlier tests for
    // this source and request failed, using the independent scalar tables.
    fn verify_witness(
        bfs: &ReachabilityWorkspace,
        board: ForwardBoard,
        piece: PieceKind,
        lock: ReachableLock,
    ) {
        let LockEvidence::Rotation {
            from,
            request,
            kick_index,
            kick_dx,
            kick_dy,
            predecessor_x,
            predecessor_y,
        } = lock.evidence
        else {
            return;
        };
        let template = bfs.templates[piece_index(piece)].as_ref().unwrap();
        let source = state_index(
            10,
            template.ceiling,
            State {
                rotation: from,
                x: predecessor_x,
                y: predecessor_y,
            },
        )
        .unwrap();
        let target = state_index(
            10,
            template.ceiling,
            State {
                rotation: lock.rotation,
                x: lock.x,
                y: lock.y,
            },
        )
        .unwrap();
        let slot = (0..3)
            .find(|&slot| replay_rotation_request(slot) == request)
            .unwrap();
        assert_eq!(bfs.scratch.visited[source], bfs.scratch.generation);
        assert_eq!(
            first_successful_kick::<4>(template, board, source, slot),
            Some(RotationTarget {
                state: target as u16,
                kick_index,
                kick_dx,
                kick_dy
            })
        );
    }

    fn verify_scoring(
        board: ForwardBoard,
        height: u8,
        piece: PieceKind,
        lock: ReachableLock,
        expected: ReachableLock,
    ) {
        let (corners, front) =
            crate::search::t_corner_counts(board, height, piece, lock.rotation, lock.x, lock.y);
        let (_, _, cleared) = crate::board::place_and_clear(10, height, board.union(lock.mask));
        let edge = |l: ReachableLock| {
            ScoringExecutionEdge::new(
                0,
                0,
                piece,
                l.rotation,
                l.x,
                l.y,
                cleared,
                corners,
                front,
                l.evidence.scoring(l.rotation, l.immobile),
            )
        };
        use SpinProfileId::*;
        for profile in [
            Disabled,
            TSpinSimple,
            TSpins,
            TSpinsPlus,
            AllSpin,
            AllSpinPlus,
            AllMini,
            AllMiniPlus,
        ] {
            assert_eq!(
                SpinDetector::detect_scoring_edge(edge(lock), profile),
                SpinDetector::detect_scoring_edge(edge(expected), profile),
                "{profile:?} {lock:?} {expected:?}"
            );
        }
    }

    #[test]
    fn single_mask_membership_matches_all_grounded_poses() {
        use crate::reachability::{grounded, ReachabilityTemplate};
        use std::collections::HashSet;

        let mut seed = 927_u64;
        let mut saw_alias = false;
        let mut saw_unreachable = false;
        let mut saw_plain_only = false;
        let mut saw_both = false;
        for rule in [
            RuleProfileId::NoKick,
            RuleProfileId::Srs,
            RuleProfileId::SrsPlus,
            RuleProfileId::SrsX,
            RuleProfileId::Jstris180,
        ] {
            for height in [1_u8, 4, 8, 12, 13, 24, 25] {
                let mut work = ReachabilityWorkspace::new(height, rule).unwrap();
                for piece in PieceKind::STANDARD_TETROMINOES {
                    let template = ReachabilityTemplate::compile(height, piece, rule).unwrap();
                    let mut scattered = ForwardBoard::EMPTY;
                    for bit in 0..u16::from(height) * 10 {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                        if seed >> 62 == 0 {
                            scattered.insert(bit);
                        }
                    }
                    // The O at (0,0) can slide in from the right but cannot
                    // drop vertically through the overhang at (0,2).
                    let roof = ForwardBoard::from_words([1 << 20, 0, 0, 0]);
                    for board in [ForwardBoard::EMPTY, scattered, roof] {
                        if board == roof && height < 3 {
                            continue;
                        }
                        let locks = work.reachable_locks(board, piece, true, true);
                        let expected: HashSet<_> = locks.iter().map(|lock| lock.mask).collect();
                        let rotated: HashSet<_> = locks
                            .iter()
                            .filter(|lock| lock.evidence.last_action_was_rotation())
                            .map(|lock| lock.mask)
                            .collect();
                        saw_both |= locks.iter().any(|lock| {
                            !lock.evidence.last_action_was_rotation()
                                && rotated.contains(&lock.mask)
                        });
                        if board == roof && piece == PieceKind::O {
                            assert!(expected.contains(&ForwardBoard::from_words([0xc03, 0, 0, 0])));
                        }
                        assert!(!work.can_lock(board, piece, ForwardBoard::EMPTY));
                        assert!(!work.can_rotate_into(board, piece, ForwardBoard::EMPTY));
                        // Enumerate physical candidates independently of the
                        // plane kernel, including inaccessible empty pockets.
                        let mut seen = HashSet::new();
                        for (i, &mask) in template.state_masks.iter().enumerate() {
                            if !template.lock_inside_field[i] || board.intersects_words::<4>(mask) {
                                continue;
                            }
                            assert_eq!(
                                work.can_replay_lock(board, piece, mask),
                                expected.contains(&mask),
                                "replay {height} {piece:?} {rule:?} {board:?} {mask:?}"
                            );
                            if !grounded::<4>(&template, board, i) {
                                continue;
                            }
                            saw_alias |= !seen.insert(mask);
                            let reachable = expected.contains(&mask);
                            saw_unreachable |= !reachable;
                            saw_plain_only |= reachable && !rotated.contains(&mask);
                            assert_eq!(
                                work.can_rotate_into(board, piece, mask),
                                rotated.contains(&mask),
                                "rotation {rule:?} {height} {piece:?} {board:?} {mask:?}"
                            );
                            assert_eq!(
                                work.can_lock(board, piece, mask),
                                reachable,
                                "{rule:?} {height} {piece:?} {board:?} {mask:?}"
                            );
                        }
                        assert!(expected.is_subset(&seen));
                    }
                }
            }
        }
        assert!(saw_alias && saw_unreachable && saw_plain_only && saw_both);
    }

    #[test]
    fn low_anchor_cut_preserves_full_evidence_and_membership() {
        use crate::reachability::{grounded, ReachabilityTemplate};

        let mut seed = 0x93faa64d_u64;
        let mut above_word = false;
        for rule in [
            RuleProfileId::NoKick,
            RuleProfileId::Srs,
            RuleProfileId::SrsPlus,
            RuleProfileId::SrsX,
            RuleProfileId::Jstris180,
        ] {
            let profile = builtin_kick_profile(rule).unwrap();
            for piece in PieceKind::STANDARD_TETROMINOES {
                for height in [10u8, 12, 24, 25] {
                    let mut fast = ForwardPlanes::compile(height, piece, rule);
                    let limit = match &fast {
                        ForwardPlanes::Tall { max_roof, .. } => *max_roof,
                        _ => continue,
                    };
                    let ceiling = source_ceiling(height, piece, profile.supports_180(), profile);
                    let mut full = Kernel::<3>::new(height, ceiling, piece, profile);
                    let template = ReachabilityTemplate::compile(height, piece, rule).unwrap();
                    // Cross the same cutoff in both directions. Compare
                    // the actual predecessor evidence and fallback bit.
                    for h in [limit - 1, limit, limit + 1, limit] {
                        if h < 1 || h > i16::from(height) {
                            continue;
                        }
                        let mut board = ForwardBoard::EMPTY;
                        let bits = 10 * h as u16;
                        for bit in 0..bits {
                            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                            if seed >> 62 == 0 {
                                board.insert(bit);
                            }
                        }
                        board.insert(bits - 1);
                        for (retain, immobile) in
                            [(true, true), (false, false), (true, false), (false, true)]
                        {
                            let mut expected = Vec::new();
                            let mut actual = Vec::new();
                            let ok = full.solve::<false>(
                                board,
                                retain,
                                immobile,
                                &mut expected,
                                &ForwardBoard::EMPTY,
                                false,
                            );
                            assert_eq!(fast.solve(board, retain, immobile, &mut actual, false), ok);
                            assert_eq!(actual, expected, "{rule:?} {piece:?} {height} {h}");
                        }
                        for (i, &mask) in template.state_masks.iter().enumerate() {
                            if !template.lock_inside_field[i]
                                || board.intersects_words::<4>(mask)
                                || !grounded::<4>(&template, board, i)
                            {
                                continue;
                            }
                            above_word |= h <= limit && mask.words()[2] != 0;
                            for spin in [false, true] {
                                let expected = full.solve::<true>(
                                    board,
                                    spin,
                                    false,
                                    &mut Vec::new(),
                                    &mask,
                                    false,
                                );
                                assert_eq!(
                                    fast.can_lock(board, mask, spin),
                                    Some(expected),
                                    "{rule:?} {piece:?} {height} {h} {mask:?} {spin}"
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(above_word);
    }

    #[test]
    fn planes_match_bfs_in_lock_order_classes_and_spin_for_all_rules() {
        let mut seed = 321_u64;
        let mut saw_fifth = false;
        let mut saw_half = false;
        let mut saw_immobile = false;
        for rule in [
            RuleProfileId::NoKick,
            RuleProfileId::Srs,
            RuleProfileId::SrsPlus,
            RuleProfileId::SrsX,
            RuleProfileId::Jstris180,
        ] {
            for height in [1_u8, 4, 8, 12, 13, 24, 25] {
                let mut fast = ReachabilityWorkspace::new(height, rule).unwrap();
                let mut bfs = ReachabilityWorkspace::new(height, rule).unwrap();
                for piece in PieceKind::STANDARD_TETROMINOES {
                    // Reuse the workspace across empty sky, overhangs,
                    // floating pockets and top-out. Include anchors across
                    // the 64-, 128- and 192-bit placement boundaries.
                    for top in [0, height.saturating_sub(4), height] {
                        let mut board = ForwardBoard::EMPTY;
                        for bit in 0..u16::from(top) * 10 {
                            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                            if seed >> 62 == 0 {
                                board.insert(bit);
                            }
                        }
                        if piece != PieceKind::T {
                            // Compare product-visible order, first physical
                            // rotation, and spin evidence BEFORE field merging.
                            let keys = |locks: &[ReachableLock]| {
                                let mut masks = std::collections::HashSet::new();
                                locks
                                    .iter()
                                    .filter(|l| masks.insert(l.mask))
                                    .map(|l| {
                                        (
                                            l.mask,
                                            l.rotation,
                                            l.x,
                                            l.y,
                                            l.immobile,
                                            l.immobile && l.evidence.last_action_was_rotation(),
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            };
                            let reference = keys(bfs.reachable_locks(board, piece, true, true));
                            let compact =
                                fast.collect_forward_locks(board, piece, false, true, true);
                            assert_eq!(
                                keys(compact),
                                reference,
                                "{piece:?} {height} {rule:?} {board:?}"
                            );
                            for &lock in compact {
                                verify_witness(&bfs, board, piece, lock);
                            }
                        }
                        for (retain, immobile) in
                            [(true, true), (false, false), (true, false), (false, true)]
                        {
                            let expected =
                                bfs.reachable_locks(board, piece, retain, immobile).to_vec();
                            let actual = fast.forward_locks(board, piece, retain, immobile);
                            assert_eq!(
                                actual.len(),
                                expected.len(),
                                "{rule:?} {height} {piece:?} {board:?} {retain} {immobile}"
                            );
                            for (&lock, old) in actual.iter().zip(expected) {
                                assert_eq!(
                                    ReachableLock {
                                        evidence: old.evidence,
                                        ..lock
                                    },
                                    old
                                );
                                let class = lock.evidence.scoring_class();
                                assert_eq!(class, old.evidence.scoring_class(),
                                    "{rule:?} {height} {piece:?} {board:?} {retain} {lock:?} {old:?}");
                                verify_witness(&bfs, board, piece, lock);
                                if lock.evidence != old.evidence {
                                    verify_scoring(board, height, piece, lock, old);
                                }
                                saw_fifth |= class == ScoringEvidenceClass::FinalKickOverride;
                                saw_half |= matches!(
                                    lock.evidence,
                                    LockEvidence::Rotation {
                                        request: RotationMove::HalfTurn,
                                        ..
                                    }
                                );
                                saw_immobile |= lock.immobile;
                            }
                        }
                    }
                }
            }
        }
        assert!(saw_fifth && saw_half && saw_immobile);
    }
}
