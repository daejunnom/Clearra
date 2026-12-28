//! Only the sealed descendants are a complete input to this diagnostic.
//! The session result stays local. Never expose it as coverage of a full PC.
use super::super::super::WasmExactSearchSession;
use super::*;
use clearra_core_domain::runtime_cpu_capacity::CpuCapacity;
use clearra_pc_graph::request::{PcExecutionPolicy, RequestedSearchBackend, WorkerPolicy};
use sha2::{Digest, Sha256};
use std::time::Instant;

// Use the session's own catalog, source, compiler and prefix qualification.
// The ordinary parallel handoff consumes the retained count table exactly once.
fn prepare_sample(session: &mut WasmExactSearchSession, budget: usize) -> usize {
    let (catalog, geometry) = session.subtree_probe_inputs();
    assert_eq!(
        geometry.physical_prefix_mode(),
        PhysicalPrefixMode::SkipSubtrees
    );
    while geometry.target_preparation.is_some() {
        assert!(matches!(
            geometry.advance(catalog),
            GeometryAdvance::Pending
        ));
    }
    while geometry.expanded_nodes() < budget {
        assert!(matches!(
            geometry.advance(catalog),
            GeometryAdvance::Pending
        ));
        assert!(
            geometry.compiler.is_some(),
            "choose a smaller partial compile budget"
        );
    }
    let mut compiler = geometry.compiler.take().unwrap();
    compiler.root_family = seal_completed_children(&mut compiler, catalog);
    let mut counts = None;
    let (mut enumerator, weight) = compiler.into_enumerator(Some(&mut counts));
    let raw = usize::try_from(weight.expect("exact sample count")).unwrap();
    assert!(raw > 1, "choose a larger partial compile budget");
    enumerator.prefix.mode = geometry.prefix.mode;
    enumerator.prepare_order_pruning(catalog);
    enumerator.prefix_counts = Some(Arc::new(counts.unwrap()));
    geometry.candidate_family_count = weight;
    geometry.enumerator = Some(enumerator);
    raw
}

#[test]
#[ignore = "supervised parallel product on completed 6L subtrees"]
fn parallel_completed_subtree_probe() {
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_PROFILE").as_deref(),
        Ok("benchmark-search")
    );
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_SUPERVISED").as_deref(),
        Ok("1")
    );
    let source = std::env::var("CLEARRA_PROBE_SOURCE").unwrap();
    let default = match source.as_str() {
        "OP7P7" => 300_000,
        "P1P7P7" => 200_000,
        _ => panic!("expected OP7P7 or P1P7P7"),
    };
    let budget =
        std::env::var("CLEARRA_P1P7P7_EXPANDED_NODES").map_or(default, |n| n.parse().unwrap());
    let capacity = CpuCapacity::current().hard_limit();
    let workers = std::env::var("CLEARRA_P1P7P7_WORKERS").map_or(capacity, |n| n.parse().unwrap());
    assert!((2..=capacity).contains(&workers));
    let control = ExecutionControl::default().with_parallelism(workers);
    let profile = crate::performance::ExecutorSearchProfileSession::start().unwrap();
    let start = Instant::now();
    let query = full_bag_query(&source)
        .with_retained_trace_limit(0)
        .with_execution_policy(
            PcExecutionPolicy::mvp_default()
                .with_requested_backend(RequestedSearchBackend::Cpu)
                .with_allow_backend_fallback(false)
                .with_worker_policy(WorkerPolicy::Auto)
                .with_worker_hardware_limit(workers)
                .with_use_all_logical_processors(true)
                .with_exact_legal_board_enabled(false)
                .with_conditioned_reachability_enabled(false)
                .with_tablebase_requested(false)
                .with_precompute_build_dependencies(false),
        );
    let problem = ProblemCompiler::compile_scenario_pc(&query)
        .unwrap()
        .with_output_policy(clearra_problem::SearchOutputPolicy::Summary)
        .without_candidate_digest();
    let mut session = WasmExactSearchSession::new_for_selected_cpu(&problem).unwrap();
    let setup = start.elapsed();
    let raw = prepare_sample(&mut session, budget);
    let prepared = start.elapsed();
    let result = session
        .execute_parallel_if_worthwhile(workers, &control)
        .unwrap()
        .expect("parallel product required");
    let total = start.elapsed();
    let stages = profile.finish();
    if std::env::var_os("CLEARRA_PROBE_COSTS").is_some() {
        for stage in &stages {
            eprintln!(
                "stage {} {} {}",
                stage.name,
                stage.duration_ns / 1_000_000,
                stage.work_item_count
            );
        }
    }
    assert_eq!(result.bool_field("count_complete"), Some(true));
    assert_eq!(result.bool_field("probability_complete"), Some(true));
    let count = |name| result.usize_field(name).unwrap();
    assert_eq!(count("packing_candidate_count"), raw);
    let emitted = count("physical_prefix_emitted_candidate_count");
    assert_eq!(
        count("physical_prefix_skipped_candidate_count") + emitted,
        raw
    );
    let solutions = result.normalized_identity_count();
    assert_eq!(count("unique_solution_count"), solutions);

    // Hash every retained normalized identity and every queue word after
    // timing. The iteration streams even packed output without expanding it.
    let mut ids = Sha256::new();
    let mut visited = 0;
    let mut reference = clearra_core_domain::solution::normalized_tiling_solution::NormalizedTilingSolutionSetHasher::default();
    result
        .for_each_normalized_identity(0, solutions, |id| {
            assert_eq!(id.placement_count(), 15);
            reference.update_canonical_placements(
                id.initial_board_mask(),
                (0..id.placement_count()).map(|i| id.placement(i).unwrap()),
            );
            ids.update(id.initial_board_mask().to_le_bytes());
            ids.update(id.packed_piece_codes().to_le_bytes());
            for &mask in id.placement_masks() {
                ids.update(mask.to_le_bytes());
            }
            visited += 1;
        })
        .unwrap();
    assert_eq!(visited, solutions);
    let normalized_hash = reference.finish();
    assert_eq!(
        result.field("normalized_solution_set_hash"),
        Some(normalized_hash.as_str())
    );
    let mut union = Sha256::new();
    let mut covered = 0;
    for &word in result.coverage_pattern_words() {
        union.update(word.to_le_bytes());
        covered += word.count_ones() as usize;
    }
    assert_eq!(count("covered_pattern_count"), covered);
    let metric = |name: &str| stages.iter().find(|s| s.name == name);
    let ms = |name| metric(name).map_or(0., |s| s.duration_ns as f64 / 1e6);
    let items = |name| metric(name).map_or(0, |s| s.work_item_count);
    eprintln!(
        "PRODUCT {}",
        serde_json::json!({
            "case":source, "scope":"sealed-descendants", "expanded":budget,
            "workers":count("workers_used"), "active":count("parallel_active_workers"),
            "checks":count("physical_prefix_dependency_checks"),"negative":count("physical_prefix_negative_prefixes"),
            "raw":raw, "emitted":emitted,"rejected_before_emission":items("wasm.parallel.leaf_rejected"),"ground":count("physical_prefix_first_clear_checks"),
            "catalog":count("geometry_skeleton_count"), "cts1":normalized_hash, "solutions":solutions, "covered":covered, "build_nodes":count("total_build_order_nodes"),
            "solution_sha":format!("{:x}",ids.finalize()), "union_sha":format!("{:x}",union.finalize()),
            "setup_ms":setup.as_secs_f64()*1e3,"compile_seal_ms":(prepared-setup).as_secs_f64()*1e3,
            "dispatch_to_result_ms":(total-prepared).as_secs_f64()*1e3, "total_ms":total.as_secs_f64()*1e3,
            "collect_ms":ms("wasm.parallel.packed_rows.collect"),
            "finalize_ms":ms("wasm.parallel.packed_rows.finalize"),
            "work_ms":ms("wasm.parallel.work_and_wait"),"merge_ms":ms("wasm.parallel.merge"),
            "upper_ms":ms("wasm.candidate.strict_prefix.upper"),"reverse_ms":ms("wasm.candidate.strict_prefix.reverse"),
            "sparse_states":items("wasm.candidate.sparse_subsets"),
            "lazy_ms":ms("wasm.candidate.lazy_membership"),
            "lazy_calls":metric("wasm.candidate.lazy_membership").map_or(0,|s|s.invocation_count),
            "lazy_states":items("wasm.candidate.lazy_subsets"),"lazy_reverse":items("wasm.candidate.lazy_reverse"),
            "retained_slots_bytes":result.usize_field("parallel_handoff_result_slots_bytes"),
            "assembly_slots_bytes":result.usize_field("parallel_assembly_result_slots_bytes"),
        })
    );
}
