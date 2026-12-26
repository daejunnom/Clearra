//! Differential check of the SRS+ 7+4 split on real, complete inventory rows.
//! The first argument is the output of p7p4_inventory.
#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
#[path = "support/bag_split.rs"]
mod bag_split;
#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
#[path = "support/p7p4.rs"]
mod p7p4;

#[cfg(not(all(feature = "parallel", not(target_family = "wasm"))))]
fn main() {
    eprintln!("p7p4_crosscheck requires native --features parallel");
}

#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
fn main() {
    check::run();
}

#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
mod check {
    use super::{
        bag_split::{Board, Split, Value, COLS, ROWS, SECOND},
        p7p4,
    };
    use clearra_core_domain::{
        board::board_size::BoardSize, execution_cancellation::ExecutionControl,
        solution::normalized_tiling_solution::StandardBoard64TilingIdentity as Identity,
    };
    use clearra_core_executor::WasmCpuSearchBackend;
    use clearra_geometry::layout::board64_layout::Board64Layout;
    use clearra_objectives::policy::score_objective_policy::ScoreObjectivePolicy;
    use clearra_postprocess::{
        score_profile_with_memory_guard, ExactScoringExecutionMaterializer as Dense,
    };
    use clearra_replay::{ExactScoringExecutionBatch, ExactScoringExecutionGraph};
    use clearra_rules::profile::replay_encoding::{replay_kick_profile_id, replay_rule_profile_id};
    use clearra_supply::execution_automaton::piece_tag;
    use std::{collections::BTreeSet, sync::OnceLock};

    const PER_SHAPE: usize = 48;
    const TILE: usize = 521; // Cross word boundaries, including a partial final word.
    const MIB: u128 = 1024 * 1024;

    fn doubles(id: Identity) -> usize {
        let mut count = [0; 7];
        for i in 0..id.placement_count() {
            count[usize::from(piece_tag(id.placement(i).unwrap().piece()) - 1)] += 1;
        }
        let mut mask = 0;
        for (i, n) in count.into_iter().enumerate() {
            assert!(n <= 2);
            if n == 2 {
                mask |= 1 << i;
            }
        }
        mask
    }

    fn select(inventory: Vec<Identity>) -> Vec<Identity> {
        let mut groups = [Vec::new(), Vec::new()];
        for (i, &id) in inventory.iter().enumerate() {
            let shape = doubles(id).count_ones() as usize;
            groups[shape - 3].push(i);
        }
        let mut selected = Vec::new();
        for group in groups {
            assert!(group.len() >= PER_SHAPE);
            for i in 0..PER_SHAPE {
                selected.push(inventory[group[i * (group.len() - 1) / (PER_SHAPE - 1)]]);
            }
        }
        selected.sort_unstable();
        assert!(selected.windows(2).all(|w| w[0] < w[1]));
        selected
    }

    struct Snapshot {
        graph: ExactScoringExecutionGraph,
        scores: Vec<[Value; COLS]>,
    }

    pub fn run() {
        let path = std::env::args_os().nth(1).expect("inventory path");
        let ids = select(p7p4::read(path).expect("canonical inventory"));
        let workers = std::thread::available_parallelism().unwrap().get();
        let control = ExecutionControl::default().with_parallelism(workers);
        let problem = p7p4::compile(workers, true);
        let universe = problem.piece_source().materialized_universe().unwrap();
        let policy = ScoreObjectivePolicy::summary();
        let (profile, _) = score_profile_with_memory_guard(policy, 0, u128::MAX).unwrap();
        let split = Split::new(&problem);
        let slots: Vec<_> = (0..ids.len()).map(|_| OnceLock::new()).collect();
        // The validation snapshot alone retains a small family to replay the
        // same physical edges through both independent queue evaluators.
        WasmCpuSearchBackend::visit_scoring_graphs(
            &problem,
            &ids,
            &control,
            256 * MIB,
            2 * MIB,
            1024 * MIB,
            |_| Ok(Board::new()),
            |board, i, graph| {
                assert_eq!(graph.candidate_id(), i as u64 + 1);
                assert_eq!(graph.identity(), ids[i]);
                board.solve(&split, graph, &profile, &control)?;
                assert_eq!(board.doubles, doubles(ids[i]));
                for (row, &bits) in board.scores.iter().zip(&board.active) {
                    for (j, v) in row.iter().enumerate() {
                        assert_eq!(v.score != 0, bits & (1 << j) != 0);
                    }
                }
                slots[i]
                    .set(Snapshot {
                        graph: graph.clone(),
                        scores: board.scores.clone(),
                    })
                    .map_err(|_| "duplicate graph ordinal")
            },
        )
        .expect("complete graph stream");
        let rows: Vec<_> = slots.into_iter().map(|s| s.into_inner().unwrap()).collect();
        let mut first = [usize::MAX; 5040];
        for (a, pair) in split.first.iter().enumerate() {
            for &rank in pair {
                assert_eq!(first[rank], usize::MAX);
                first[rank] = a;
            }
        }
        assert!(first.iter().all(|&a| a < ROWS));

        // Include both orders of the initial pair, plus the complete set of
        // variants of one successful suffix per board and an impossible one.
        let mut ranks = BTreeSet::new();
        let mut add_pair = |a: usize, b: usize| {
            for p in split.first[a] {
                ranks.insert(p * SECOND + b);
            }
        };
        for i in 0..512 {
            add_pair((i * 701) % ROWS, (i * 401) % SECOND);
        }
        let mut inverse = Vec::new();
        for (id, row) in ids.iter().zip(&rows) {
            let required = doubles(*id);
            let columns = &split.columns[required];
            let mut lanes = [None; SECOND];
            for (lane, copies) in columns.ranks.iter().enumerate() {
                for &rank in &copies[..columns.copies] {
                    assert!(lanes[usize::from(rank)].replace(lane).is_none());
                }
            }
            for (b, lane) in lanes.iter().enumerate() {
                let q = universe.sequence_at(b);
                let supplied = q[7..]
                    .iter()
                    .fold(0usize, |m, &p| m | (1 << (piece_tag(p) - 1)));
                assert_eq!(lane.is_some(), supplied & required == required);
            }
            let (a, j) = row
                .scores
                .iter()
                .enumerate()
                .find_map(|(a, values)| values.iter().position(|v| v.score != 0).map(|j| (a, j)))
                .unwrap();
            for &b in &columns.ranks[j][..columns.copies] {
                add_pair(a, usize::from(b));
            }
            add_pair(a, lanes.iter().position(Option::is_none).unwrap());
            inverse.push(lanes);
        }
        let ranks: Vec<_> = ranks.into_iter().collect();
        assert!(ranks.len() >= 1024);
        let layout = Board64Layout::new(BoardSize::new(10, 4).unwrap()).unwrap();
        let kick = problem.kick_profile();
        let mut successes = vec![0usize; ids.len()];
        let mut incompatible = 0;
        let mut blocked = 0;
        let mut score_sum = 0u64;
        let mut attack_sum = 0u64;
        for tile in ranks.chunks(TILE) {
            let patterns = tile
                .iter()
                .map(|&r| universe.sequence_at(r).into_owned())
                .collect();
            let batch = ExactScoringExecutionBatch::new(
                layout,
                0,
                patterns,
                0,
                None,
                true,
                false,
                false,
                replay_kick_profile_id(kick.profile_id()),
                replay_rule_profile_id(kick.source_rule()),
                rows.iter().map(|r| r.graph.clone()).collect(),
                true,
            );
            let (dense, _) = Dense::materialize_score_cells_with_memory_limit(
                &batch,
                policy,
                &control,
                512 * MIB,
                1024 * MIB,
            )
            .expect("checked dense reference");
            assert!(dense.complete());
            let mut actual = vec![None; ids.len() * tile.len()];
            for cell in dense.scored_executions() {
                let slot = cell.source_ordinal();
                assert_eq!(cell.candidate_identity(), ids[slot / tile.len()]);
                assert_eq!(cell.pattern_id(), slot % tile.len());
                assert!(actual[slot]
                    .replace((cell.score(), cell.attack()))
                    .is_none());
            }
            for (i, row) in rows.iter().enumerate() {
                for (k, &rank) in tile.iter().enumerate() {
                    let value =
                        inverse[i][rank % SECOND].map(|j| row.scores[first[rank / SECOND]][j]);
                    let split_score = value
                        .filter(|s| s.score != 0)
                        .map(|s| (u64::from(s.score - 1), u32::from(s.attack)));
                    assert_eq!(
                        actual[i * tile.len() + k],
                        split_score,
                        "board {i}, rank {rank}"
                    );
                    match split_score {
                        Some((score, attack)) => {
                            successes[i] += 1;
                            score_sum += score;
                            attack_sum += u64::from(attack);
                        }
                        None if value.is_none() => incompatible += 1,
                        None => blocked += 1,
                    }
                }
            }
        }
        assert!(successes
            .iter()
            .all(|&n| n > 0 && n < ranks.len() && n % 2 == 0));
        let success = successes.iter().sum::<usize>();
        let pairs = ids.len() * ranks.len();
        assert_eq!(pairs, success + blocked + incompatible);
        assert!(blocked > 0 && incompatible > 0);
        println!(
            "boards={} three_doubles={PER_SHAPE} four_doubles={PER_SHAPE} queues={} pairs={pairs} successes={success} incompatible={incompatible} blocked={blocked} score_sum={score_sum} attack_sum={attack_sum}",
            ids.len(), ranks.len(),
        );
    }
}
