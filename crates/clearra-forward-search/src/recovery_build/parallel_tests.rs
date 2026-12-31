use super::*;
use crate::CrossStageEarlyLimit;
use clearra_core_domain::{
    board::standard_pc_board::Board256Mask, execution_cancellation::ExecutionControl,
};
use clearra_rules::profile::rule_profile::RuleProfileId;
use clearra_scoring::profile::SpinProfileId;

pub(super) fn query() -> RecoveryBuildQuery {
    RecoveryBuildQuery {
        chain_stages: Vec::new(),
        all_solutions: false,
        minimum_solutions: false,
        required_solution_keys: Vec::new(),
        minimum_source_identity: None,
        fields: RecoveryBuildFields {
            height: 8,
            initial: Board256Mask::EMPTY,
            middle: Board256Mask::from_words([15, 0, 0, 0]),
            result: Board256Mask::from_words([0xc030, 0, 0, 0]),
        },
        first_supply: "[IO]".into(),
        second_supply: "[IO]".into(),
        early_limit: CrossStageEarlyLimit::Auto,
        allow_piece_exchange: true,
        hold_enabled: false,
        preserve_b2b: false,
        initial_b2b: true,
        rule_profile: RuleProfileId::SrsPlus,
        spin_profile: SpinProfileId::AllSpinPlus,
    }
}
fn complete(
    worker: &mut RecoveryBuildParallelWorker,
    task: &[u8],
    control: &ExecutionControl,
) -> Vec<u8> {
    let mut output = worker.consume(task, control).unwrap();
    while worker.has_pending_work() {
        output = worker.advance(control).unwrap();
    }
    output.unwrap()
}

#[test]
fn recovery_build_rejects_workers_using_board_only_reflections() {
    let coordinator = RecoveryBuildParallelCoordinator::new(query(), 2).unwrap();
    let mut initialization = coordinator.worker_initialization();
    assert!(RecoveryBuildParallelWorker::is_initialization(
        &initialization
    ));
    initialization[4] = 5;
    assert!(!RecoveryBuildParallelWorker::is_initialization(
        &initialization
    ));
    assert!(RecoveryBuildParallelWorker::new(&initialization).is_err());
}

#[test]
fn recovery_build_shared_input_preserves_wire_results_and_request_binding() {
    for all_solutions in [false, true] {
        let mut q = query();
        q.all_solutions = all_solutions;
        let control = ExecutionControl::default();
        let expected = q.search(&control).unwrap();
        let mut coordinator = RecoveryBuildParallelCoordinator::new(q.clone(), 2).unwrap();
        let mut shared =
            RecoveryBuildParallelWorker::from_shared(coordinator.shared_worker_initialization())
                .unwrap();
        let mut transported =
            RecoveryBuildParallelWorker::new(&coordinator.worker_initialization()).unwrap();
        q.hold_enabled = !q.hold_enabled;
        let foreign = RecoveryBuildParallelCoordinator::new(q, 2).unwrap();
        let mut foreign =
            RecoveryBuildParallelWorker::from_shared(foreign.shared_worker_initialization())
                .unwrap();
        loop {
            let (status, task) = coordinator.produce(32, &control).unwrap();
            match status {
                RecoveryBuildParallelProduce::Batch => {
                    assert!(foreign.consume(&task, &control).is_err());
                    let result = complete(&mut shared, &task, &control);
                    assert_eq!(result, complete(&mut transported, &task, &control));
                    coordinator.absorb(&result, &control).unwrap();
                }
                RecoveryBuildParallelProduce::Completed => break,
                RecoveryBuildParallelProduce::Pending => {
                    assert!(coordinator.has_pending_preparation());
                }
                RecoveryBuildParallelProduce::Cancelled => panic!("unexpected cancellation"),
            }
        }
        assert_eq!(coordinator.finish(&control).unwrap(), expected);
    }
}

#[test]
fn recovery_build_parallel_reordered_pairs_preserve_exact_report() {
    for hold in [false, true] {
        for exchange in [false, true] {
            for preserve in [false, true] {
                let mut q = query();
                q.hold_enabled = hold;
                q.allow_piece_exchange = exchange;
                q.preserve_b2b = preserve;
                let control = ExecutionControl::default();
                let serial = q.search(&control).unwrap();
                assert_eq!(serial.possible, 4);
                for workers in [2, 3, 11] {
                    let mut coordinator =
                        RecoveryBuildParallelCoordinator::new(q.clone(), workers).unwrap();
                    let mut worker =
                        RecoveryBuildParallelWorker::new(&coordinator.worker_initialization())
                            .unwrap();
                    let mut results = Vec::new();
                    loop {
                        let (status, task) = coordinator.produce(32, &control).unwrap();
                        if status != RecoveryBuildParallelProduce::Batch {
                            break;
                        }
                        results.push(complete(&mut worker, &task, &control));
                    }
                    assert!(results.len() > 1);
                    for result in results.into_iter().rev() {
                        coordinator.absorb(&result, &control).unwrap();
                    }
                    assert_eq!(
                        coordinator.produce(32, &control).unwrap().0,
                        RecoveryBuildParallelProduce::Completed
                    );
                    assert_eq!(coordinator.finish(&control).unwrap(), serial);
                }
            }
        }
    }
}
#[test]
fn recovery_build_parallel_rejects_duplicate_foreign_truncated_and_missing_results() {
    let control = ExecutionControl::default();
    let mut c = RecoveryBuildParallelCoordinator::new(query(), 2).unwrap();
    let mut w = RecoveryBuildParallelWorker::new(&c.worker_initialization()).unwrap();
    let (_, task) = c.produce(1, &control).unwrap();
    let result = complete(&mut w, &task, &control);
    for len in [0, 4, result.len() - 1] {
        assert!(c.absorb(&result[..len], &control).is_err());
    }
    let mut trailing = result.clone();
    trailing.push(0);
    assert!(c.absorb(&trailing, &control).is_err());
    let mut q = query();
    q.hold_enabled = true;
    let mut wrong = RecoveryBuildParallelWorker::new(
        &RecoveryBuildParallelCoordinator::new(q, 2)
            .unwrap()
            .worker_initialization(),
    )
    .unwrap();
    assert!(wrong.consume(&task, &control).is_err());
    c.absorb(&result, &control).unwrap();
    assert!(c.absorb(&result, &control).is_err());
    assert!(c.finish(&control).is_err());
}
#[test]
fn recovery_build_parallel_cancellation_does_not_certify_no_path() {
    let control = ExecutionControl::default();
    let mut c = RecoveryBuildParallelCoordinator::new(query(), 2).unwrap();
    let mut w = RecoveryBuildParallelWorker::new(&c.worker_initialization()).unwrap();
    let (_, task) = c.produce(32, &control).unwrap();
    control.cancellation.handle().cancel();
    assert_eq!(
        c.produce(32, &control).unwrap().0,
        RecoveryBuildParallelProduce::Cancelled
    );
    assert!(w.consume(&task, &control).is_err());
    assert!(c.finish(&control).is_err());
}
#[test]
fn recovery_build_parallel_p7_product_is_lazy_and_reorder_window_is_bounded() {
    let mut q = query();
    // Seven first-origin locks are required, so this exercises real
    // dispatch instead of the impossible source quota certificate.
    q.fields.initial = Board256Mask::from_words([0xc0383f3fc7, 0, 0, 0]);
    q.fields.middle = Board256Mask::from_words([0x3ff3fc7c0c038, 0, 0, 0]);
    q.fields.result = Board256Mask::from_words([0x30483f07f3f8f, 0, 0, 0]);
    q.first_supply = "P7".into();
    q.second_supply = "P7".into();
    let mut c = RecoveryBuildParallelCoordinator::new(q, 2).unwrap();
    assert_eq!(c.progress().possible, 25_401_600);
    let control = ExecutionControl::default();
    let mut issued = 0;
    loop {
        let (status, bytes) = c.produce(32, &control).unwrap();
        if status == RecoveryBuildParallelProduce::Pending {
            break;
        }
        assert_eq!(status, RecoveryBuildParallelProduce::Batch);
        assert!(bytes.len() < 2048);
        issued += 1;
        assert!(issued <= 8);
    }
    assert_eq!(issued, 8);
    assert_eq!(c.progress().issued, 8 * 5040);
    assert_eq!(c.progress().completed, 0);
    assert!(c.finish(&control).is_err());
}
#[test]
fn recovery_build_parallel_worker_yields_within_stage_language_without_repeating_one() {
    let mut q = query();
    q.first_supply = "*".into();
    q.second_supply = "*".into();
    let control = ExecutionControl::default();
    let expected = q.search(&control).unwrap();
    let mut c = RecoveryBuildParallelCoordinator::new(q, 2).unwrap();
    let mut w = RecoveryBuildParallelWorker::new(&c.worker_initialization()).unwrap();
    let mut yields = 0;
    loop {
        let (status, task) = c.produce(32, &control).unwrap();
        match status {
            RecoveryBuildParallelProduce::Completed => break,
            RecoveryBuildParallelProduce::Batch => {
                let mut result = w.consume(&task, &control).unwrap();
                while w.has_pending_work() {
                    assert!(w.consume(&task, &control).is_err());
                    yields += 1;
                    result = w.advance(&control).unwrap();
                }
                c.absorb(&result.unwrap(), &control).unwrap();
            }
            _ => panic!("single outstanding task must make progress"),
        }
    }
    assert!(yields > 0);
    assert_eq!(w.progress().completed, 49);
    assert_eq!(c.finish(&control).unwrap(), expected);
}

#[test]
fn recovery_build_finished_out_of_order_work_releases_dispatch_capacity() {
    let control = ExecutionControl::default();
    let mut q = query();
    q.first_supply = "*".into();
    q.second_supply = "*".into();
    let mut c = RecoveryBuildParallelCoordinator::new(q, 1).unwrap();
    let init = c.worker_initialization();
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let (state, bytes) = c.produce(1, &control).unwrap();
        assert_eq!(state, RecoveryBuildParallelProduce::Batch);
        tasks.push(bytes);
    }
    assert_eq!(
        c.produce(1, &control).unwrap().0,
        RecoveryBuildParallelProduce::Pending
    );
    let mut w = RecoveryBuildParallelWorker::new(&init).unwrap();
    let mut result = w.consume(&tasks[1], &control).unwrap();
    while result.is_none() {
        result = w.advance(&control).unwrap();
    }
    c.absorb(&result.unwrap(), &control).unwrap();
    // Task zero remains outstanding. Previously all slots stayed occupied.
    assert_eq!(
        c.produce(1, &control).unwrap().0,
        RecoveryBuildParallelProduce::Batch
    );
}

#[test]
fn recovery_build_slow_first_shard_does_not_starve_idle_workers() {
    let mut q = query();
    q.first_supply = "*".into();
    q.second_supply = "[IO]".into();
    let control = ExecutionControl::default();
    let mut c = RecoveryBuildParallelCoordinator::new(q.clone(), 1).unwrap();
    let mut w = RecoveryBuildParallelWorker::new(&c.worker_initialization()).unwrap();
    let (_, first) = c.produce(1, &control).unwrap();
    // Leave rank zero outstanding and complete later ranks. Each completion
    // must release a live slot, even though probability merge waits for zero.
    for _ in 1..7 {
        let (status, task) = c.produce(1, &control).unwrap();
        assert_eq!(status, RecoveryBuildParallelProduce::Batch);
        let result = complete(&mut w, &task, &control);
        c.absorb(&result, &control).unwrap();
        assert!(c.absorb(&result, &control).is_err());
    }
    assert_eq!(c.progress().completed, 12);
    assert_eq!(
        c.produce(1, &control).unwrap().0,
        RecoveryBuildParallelProduce::Pending
    );
    c.absorb(&complete(&mut w, &first, &control), &control)
        .unwrap();
    assert_eq!(c.finish(&control).unwrap(), q.search(&control).unwrap());
}

#[test]
fn recovery_source_quota_proves_full_impossible_product_without_dispatch() {
    let control = ExecutionControl::default();
    for catalog in [false, true] {
        let mut q = query();
        q.all_solutions = catalog;
        q.first_supply = "P4".into();
        q.second_supply = "P4".into();
        q.hold_enabled = true;
        let mut coordinator = RecoveryBuildParallelCoordinator::new(q, 6).unwrap();
        let (status, packet) = coordinator.produce(32, &control).unwrap();
        assert_eq!(status, RecoveryBuildParallelProduce::Completed);
        assert!(packet.is_empty());
        let report = coordinator.finish(&control).unwrap();
        assert_eq!(report.possible, 705_600);
        assert_eq!(report.evaluated, report.possible);
        assert_eq!(report.no_path_count, report.possible);
        assert_eq!(report.no_path_probability, 1.0);
        assert_eq!(report.states, 0);
        assert_eq!(report.solutions_complete, catalog);
    }
}

#[test]
fn recovery_source_quota_allows_one_held_surplus_and_unread_final_suffix() {
    let control = ExecutionControl::default();
    let mut q = query();
    q.first_supply = "IJ".into();
    q.second_supply = "OTZ".into();
    for catalog in [false, true] {
        q.all_solutions = catalog;
        q.hold_enabled = false;
        assert_eq!(q.search(&control).unwrap().no_path_count, 1);
        q.hold_enabled = true;
        assert_eq!(q.search(&control).unwrap().normal_count, 1);
    }
}

#[test]
fn recovery_exchange_groups_match_single_row_coverage_and_witness() {
    let control = ExecutionControl::default();
    let mut q = query();
    q.first_supply = "P3".into();
    q.fields.middle = Board256Mask::from_words([0x1c1ff, 0, 0, 0]);
    q.fields.result = Board256Mask::from_words([0x8020080200, 0, 0, 0]);
    let mut grouped = q.search(&control).unwrap();
    assert!(grouped.normal_count > 0);
    let mut coordinator = RecoveryBuildParallelCoordinator::new(q, 3).unwrap();
    let mut worker =
        RecoveryBuildParallelWorker::from_shared(coordinator.shared_worker_initialization())
            .unwrap();
    loop {
        let (status, task) = coordinator.produce(1, &control).unwrap();
        if status == RecoveryBuildParallelProduce::Completed {
            break;
        }
        assert_eq!(status, RecoveryBuildParallelProduce::Batch);
        coordinator
            .absorb(&complete(&mut worker, &task, &control), &control)
            .unwrap();
    }
    let mut single = coordinator.finish(&control).unwrap();
    // Different sharing changes work counters, never the actual solution.
    assert!(grouped.states < single.states);
    for report in [&mut grouped, &mut single] {
        report.states = 0;
        for example in [&mut report.normal_example, &mut report.recovery_example]
            .into_iter()
            .flatten()
        {
            example.path.states = 0;
        }
    }
    assert!((grouped.normal_probability - single.normal_probability).abs() < 1e-12);
    assert!((grouped.recovery_probability - single.recovery_probability).abs() < 1e-12);
    assert!((grouped.no_path_probability - single.no_path_probability).abs() < 1e-12);
    grouped.normal_probability = single.normal_probability;
    grouped.recovery_probability = single.recovery_probability;
    grouped.no_path_probability = single.no_path_probability;
    assert_eq!(grouped, single);
}
