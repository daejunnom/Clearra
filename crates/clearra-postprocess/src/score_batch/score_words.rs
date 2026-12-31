//! Lift the success-queue supply product to ordered max-score reduction.
//! One bit represents one source pattern. DFS order is preserved *per bit*,
//! including ties whose attacks differ. Only compact scores use this quotient.
use super::score_bands::Band;
use super::score_combinations::Combinations;
use super::*;
use crate::score_batch::execution_supply::available_piece;
use clearra_supply::execution_automaton::{piece_tag, SupplyWord};
use ExactScoreCellMaterializationError as Error;

pub(super) const LANES: usize = u64::BITS as usize;

#[derive(Clone, Copy, Default)]
struct Draw {
    cursor: Option<usize>,
    masks: [u64; 8],
    eligible: u8,
    end: u64,
    after_end: u64,
}

impl Draw {
    fn mask(self, code: u8) -> u64 {
        self.masks[usize::from(code)]
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Prefix {
    node: u32,
    cursor: u16,
    combo: u16,
    held: u8,
    b2b: bool,
}

#[derive(Clone, Copy, Default)]
struct Entry {
    prefix: Prefix,
    score: u64,
    lanes: u64,
}

impl Entry {
    // Each move advances the cursor. Therefore a matching prefix has
    // finished, and has already contributed every possible continuation.
    // A collision or eviction merely loses a pruning opportunity.
    fn remaining(&mut self, prefix: Prefix, score: u64, mut lanes: u64) -> u64 {
        if self.prefix == prefix && self.score >= score {
            let fresh = lanes & !self.lanes;
            if self.score == score {
                self.lanes |= lanes;
                return fresh;
            }
            if fresh == 0 {
                return 0;
            }
            lanes = fresh;
        }
        *self = Self {
            prefix,
            score,
            lanes,
        };
        lanes
    }
}

pub(super) struct WordWorkspace {
    plan: Combinations,
    compiled: Option<(usize, bool)>,
    draws: Vec<Draw>,
    word: (usize, usize),
    memo: Vec<Entry>,
    best: Vec<Option<ScoreCellBestExecution>>,
    pub(super) bands: Vec<Band>,
}

fn slots(nodes: usize) -> usize {
    if nodes < 8 {
        0
    } else {
        nodes.min(1024).next_power_of_two() * 2
    }
}

fn columns(nodes: usize) -> usize {
    nodes.saturating_add(2).min(32)
}

fn scratch<T: Default + Clone>(len: usize) -> Result<Vec<T>, Error> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(len)
        .map_err(|_| Error::AllocationFailed)?;
    buffer.resize(len, T::default());
    Ok(buffer)
}

impl WordWorkspace {
    pub(super) fn scratch_bytes(nodes: usize, cells: usize, patterns: usize) -> (u128, u128) {
        let prefixes = slots(nodes) * size_of::<Entry>()
            + cells.min(LANES) * (size_of::<Option<ScoreCellBestExecution>>() + size_of::<Band>());
        (
            prefixes as u128 + Combinations::scratch_bytes(nodes, patterns),
            (columns(nodes) * size_of::<Draw>()) as u128,
        )
    }

    pub(super) fn try_new(projection: ExactScoreCellMemoryProjection) -> Result<Self, Error> {
        let mut bands = Vec::new();
        bands
            .try_reserve_exact(projection.cell_capacity.min(LANES))
            .map_err(|_| Error::AllocationFailed)?;
        Ok(Self {
            bands,
            plan: Combinations::try_new(
                projection.max_path_len,
                projection.pattern_count.min(projection.cell_capacity),
            )?,
            compiled: None,
            draws: scratch(columns(projection.max_path_len))?,
            word: (0, 0),
            memo: scratch(slots(projection.max_path_len))?,
            best: scratch(projection.cell_capacity.min(LANES))?,
        })
    }

    // Transpose only positions reached by this word. Adjacent graphs reuse
    // the same masks. A long sequence may evict a column, never a pattern.
    fn draw(&mut self, batch: &ExactScoringExecutionBatch, cursor: usize) -> Draw {
        let index = cursor % self.draws.len();
        let column = &mut self.draws[index];
        if column.cursor != Some(cursor) {
            *column = Draw {
                cursor: Some(cursor),
                ..Draw::default()
            };
            let (start, count) = self.word;
            for (i, sequence) in batch.patterns()[start..start + count].iter().enumerate() {
                let bit = 1_u64 << i;
                if cursor == sequence.len() {
                    column.end |= bit;
                }
                if cursor.checked_sub(1) == Some(sequence.len()) {
                    column.after_end |= bit;
                }
                if let Some(piece) = available_piece(batch, sequence, cursor) {
                    let code = piece_tag(piece);
                    column.masks[usize::from(code)] |= bit;
                    column.eligible |= 1 << code;
                } else if cursor == sequence.len() {
                    // No inferred seventh piece: terminal Hold release only.
                    column.masks[0] |= bit;
                }
            }
        }
        *column
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        &mut self,
        batch: &ExactScoringExecutionBatch,
        graph_id: usize,
        start: usize,
        count: usize,
        profile: &ScoreProfile,
        initial: ScoreState,
        control: &ExecutionControl,
    ) -> Result<bool, Error> {
        debug_assert!((1..=LANES).contains(&count));
        let graph = &batch.graphs()[graph_id];
        self.bands.clear();
        let ordinal = graph_id * batch.patterns().len() + start;
        if self.compiled.map(|v| v.0) != Some(graph_id) {
            let ok = self.plan.compile(batch, graph, profile, initial, control)?;
            self.compiled = Some((graph_id, ok));
        }
        if control.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let eligible = self.plan.eligible(batch, start, count);
        if eligible == 0 {
            return Ok(true);
        }
        if self.compiled == Some((graph_id, true)) {
            self.plan.apply_bands(eligible, |lanes, score, attack| {
                self.bands.push(Band {
                    start: ordinal,
                    lanes,
                    score,
                    attack,
                });
            });
            return Ok(true);
        }
        if self.word != (start, count) {
            self.word = (start, count);
            self.draws.fill(Draw::default());
        }
        self.memo[..slots(graph.node_count())].fill(Entry::default());
        self.best[..count].fill(None);
        let complete = self.visit(
            batch,
            graph,
            profile,
            control,
            graph.root(),
            batch.initial_cursor(),
            batch.initial_hold().map_or(0, piece_tag),
            initial,
            eligible,
        )?;
        // Uncompiled graphs retain the general evidence traversal.
        for (offset, value) in self.best[..count].iter().enumerate() {
            if let Some(ScoreCellBestExecution { score, attack }) = *value {
                let bit = 1u64 << offset;
                if let Some(last) = self
                    .bands
                    .last_mut()
                    .filter(|b| (b.score, b.attack) == (score, attack))
                {
                    last.lanes |= bit;
                } else {
                    self.bands.push(Band {
                        start: ordinal,
                        lanes: bit,
                        score,
                        attack,
                    });
                }
            }
        }
        Ok(complete)
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(
        &mut self,
        batch: &ExactScoringExecutionBatch,
        graph: &ExactScoringExecutionGraph,
        profile: &ScoreProfile,
        control: &ExecutionControl,
        node_index: u32,
        cursor: u16,
        held: u8,
        state: ScoreState,
        mut active: u64,
    ) -> Result<bool, Error> {
        if control.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let Some(node) = graph.node(node_index) else {
            return Ok(false);
        };
        let position = usize::from(cursor);
        if node.accepting() {
            if batch.projects_unplaced_lookahead() {
                let draw = self.draw(batch, position);
                active &= if held == 0 { draw.end } else { draw.after_end };
            }
            while active != 0 {
                let lane = active.trailing_zeros() as usize;
                active &= active - 1;
                if self.best[lane].is_none_or(|old| state.score() > old.score) {
                    self.best[lane] = Some(ScoreCellBestExecution {
                        score: state.score(),
                        attack: state.attack(),
                    });
                }
            }
            return Ok(true);
        }
        // Current and Swap consume one, Store consumes two and fills Hold.
        // A terminal release never reaches this point. Thus the cursor and
        // Hold occupancy uniquely determine depth for this immutable batch.
        let depth = position
            - usize::from(batch.initial_cursor())
            - usize::from(held != 0 && batch.initial_hold().is_none());
        let size = slots(graph.node_count());
        if size != 0 {
            // Score and attack increments depend on combo and B2B activity,
            // never accumulated attack or the magnitude of a positive chain.
            let prefix = Prefix {
                node: node_index,
                cursor,
                held,
                combo: state.combo().combo(),
                b2b: state.b2b_chain() > 0,
            };
            let hash = u64::from(node_index)
                ^ (u64::from(cursor) << 32)
                ^ (u64::from(held) << 48)
                ^ (u64::from(prefix.combo) << 16)
                ^ (u64::from(prefix.b2b) << 56);
            let index =
                (hash.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - size.trailing_zeros())) as usize;
            active = self.memo[index].remaining(prefix, state.score(), active);
            if active == 0 {
                return Ok(true);
            }
        }
        let draw = self.draw(batch, position);
        let mut previous_edge = None;
        let mut complete = true;
        for &edge in graph.checked_edges(node).ok_or(Error::ProjectionOverflow)? {
            let required = piece_tag(edge.piece());
            let supply = SupplyWord::matching(
                active,
                required,
                held,
                batch.hold_enabled(),
                draw.mask(required),
                || self.draw(batch, position + 1).mask(required),
            );
            let release = if batch.projects_unplaced_lookahead()
                && batch.hold_enabled()
                && held == required
                && draw.mask(0) & active != 0
                && graph.node(edge.to()).is_some_and(|child| child.accepting())
            {
                active & draw.mask(0)
            } else {
                0
            };
            if supply.current | supply.exchange | release == 0 {
                continue;
            }
            // Rotation and kick evidence may differ at equal footprints.
            let next = ScoreModelEvaluator::evaluate_classified_lock(
                profile,
                state,
                depth,
                edge.cleared_lines(),
                edge.perfect_clear(),
                SpinDetector::detect_scoring_edge_with_profile(edge, profile.spin_profile()),
            );
            if previous_edge.replace((edge.to(), required, next))
                == Some((edge.to(), required, next))
            {
                continue;
            }
            let mut step = |incoming: u8, bits: u64, advance: u16| -> Result<(), Error> {
                if depth >= graph.node_count() {
                    return Err(Error::ProjectionOverflow);
                }
                let cursor = cursor.checked_add(advance).ok_or(Error::Cancelled)?;
                complete &= self.visit(
                    batch,
                    graph,
                    profile,
                    control,
                    edge.to(),
                    cursor,
                    incoming,
                    next,
                    bits,
                )?;
                Ok(())
            };
            if !batch.hold_enabled() && held != 0 && supply.current != 0 {
                return Err(Error::Cancelled);
            }
            // At u16::MAX the scalar terminal release saturates and cannot
            // satisfy cursor == length + 1. A normal move still overflows.
            let direct = supply.current | if cursor == u16::MAX { 0 } else { release };
            if direct != 0 {
                step(held, direct, 1)?;
            }
            if supply.exchange != 0 {
                for (incoming, bits) in
                    supply.exchanges(draw.eligible, held, false, |p| draw.mask(p))
                {
                    step(incoming, bits, 1 + u16::from(held == 0))?;
                }
            }
        }
        Ok(complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dominance_is_lane_local_and_collisions_are_misses() {
        let a = Prefix {
            node: 8,
            ..Prefix::default()
        };
        let b = Prefix { combo: 1, ..a };
        let mut entry = Entry::default();
        assert_eq!(entry.remaining(a, 20, 0b011), 0b011);
        assert_eq!(entry.remaining(a, 20, 0b110), 0b100);
        assert_eq!(entry.remaining(a, 19, 0b111), 0);
        assert_eq!(entry.remaining(a, 19, 0b1011), 0b1000);
        assert_eq!(entry.remaining(a, 20, 0b1000), 0b1000);
        assert_eq!(entry.remaining(b, 10, 0b1000), 0b1000);
        assert_eq!(entry.remaining(a, 9, 0b1000), 0b1000);
    }
}
