//! Exact inventory shared by the two local SRS+ benchmark stages.
use clearra_core_domain::{
    piece::piece_kind::PieceKind,
    solution::normalized_tiling_solution::{
        normalized_tiling_solution_set_hash_from_sorted_standard_board64_identities as set_hash,
        PiecePlacementMask, StandardBoard64TilingIdentity as Identity,
    },
};
use clearra_objectives::policy::objective_policy::ObjectivePolicy;
use clearra_pc_graph::request::{
    PcCountPolicy, PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow,
    RequestedSearchBackend, SupplyWindowSize,
};
use clearra_problem::{ProblemCompiler, SearchOutputPolicy, SearchProblem};
use clearra_rules::profile::builtin_rules;
use std::{
    fs::File,
    io::{self, BufReader, Read},
    path::Path,
};

pub const COUNT: usize = 456_923;
pub const CTS: &str = "cts1:98ebe8726537b29f";

pub fn compile(workers: usize, score: bool) -> SearchProblem {
    let execution = PcExecutionPolicy::mvp_default()
        .with_requested_backend(RequestedSearchBackend::Cpu)
        .with_allow_backend_fallback(false)
        .with_workers(workers)
        .with_worker_hardware_limit(workers)
        .with_use_all_logical_processors(true)
        .with_cpu_warmup(false)
        .with_exact_legal_board_enabled(false)
        .with_conditioned_reachability_enabled(false)
        .with_tablebase_requested(false);
    let query = PcScenarioQuery::new(
        PcScenarioBoard::standard_10(4, 0),
        PcQueueInput::standard_7_bag(),
        PieceWindow::new(10),
    )
    .with_exact_pieces(Some(10))
    .with_supply_window_size(SupplyWindowSize::new(11))
    .with_min_remaining_queue(0)
    .with_allow_hold(true)
    .with_rule(builtin_rules::srs_plus())
    .with_retained_trace_limit(usize::from(score))
    .with_execution_policy(execution);
    let query = if score {
        query.with_objective(ObjectivePolicy::all().with_score_summary())
    } else {
        query.with_count_policy(PcCountPolicy::CountUnique)
    };
    let problem = ProblemCompiler::compile_scenario_pc(&query).expect("SRS+ P7P4 scenario");
    assert_eq!(
        problem
            .piece_source()
            .materialized_universe()
            .unwrap()
            .pattern_count(),
        4_233_600
    );
    if score {
        problem
    } else {
        problem
            .with_output_policy(SearchOutputPolicy::Summary)
            .without_candidate_digest()
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "incomplete or noncanonical SRS+ P7P4 inventory",
    )
}

/// Ten ordered (piece ASCII, little-endian Board64 mask) pairs per record.
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<Identity>> {
    let file = File::open(path)?;
    if file.metadata()?.len() != (COUNT * 90) as u64 {
        return Err(invalid());
    }
    let mut input = BufReader::new(file);
    let mut ids = Vec::with_capacity(COUNT);
    let mut record = [0u8; 90];
    for _ in 0..COUNT {
        input.read_exact(&mut record)?;
        let mut pieces = [PiecePlacementMask::new(PieceKind::I, 0); 10];
        for (slot, bytes) in pieces.iter_mut().zip(record.chunks_exact(9)) {
            let piece = PieceKind::from_ascii(char::from(bytes[0])).map_err(|_| invalid())?;
            let mask = u64::from_le_bytes(bytes[1..].try_into().unwrap());
            if piece.as_ascii() as u8 != bytes[0] || mask >> 40 != 0 {
                return Err(invalid());
            }
            *slot = PiecePlacementMask::new(piece, mask);
        }
        let id = Identity::from_placements(0, pieces).map_err(|_| invalid())?;
        if pieces
            .into_iter()
            .enumerate()
            .any(|(i, p)| id.placement(i) != Some(p))
            || ids.last().is_some_and(|prev| prev >= &id)
        {
            return Err(invalid());
        }
        ids.push(id);
    }
    if set_hash(&ids) != CTS {
        return Err(invalid());
    }
    Ok(ids)
}
