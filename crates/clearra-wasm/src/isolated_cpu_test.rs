use super::{
    decode_candidate_batch, WasmCommandRuntime, WasmDistributedCoordinator,
    WasmDistributedPreparation, WasmDistributedProducerAdvance, WasmDistributedVerifierRuntime,
};

/// Exercises the CPU transport as separate browser WASM instances without
/// pretending that producer and verifier share one process-global compute
/// lease. The first coordinator exports the canonical batches, the standalone
/// verifier consumes them under its own child request, and a fresh coordinator
/// reproduces the same geometry before merging the worker partials.
pub(crate) fn isolated_cpu_source(
    runtime: &WasmCommandRuntime,
    command: &str,
    slice: usize,
) -> WasmDistributedCoordinator {
    fn coordinator(runtime: &WasmCommandRuntime, command: &str) -> WasmDistributedCoordinator {
        match WasmDistributedCoordinator::prepare(runtime, command)
            .expect("distributed CPU preparation")
        {
            WasmDistributedPreparation::Coordinator(coordinator) => coordinator,
            WasmDistributedPreparation::Serial => {
                panic!("multi-worker CPU request unexpectedly selected serial execution")
            }
            WasmDistributedPreparation::Ready(result) => panic!(
                "multi-worker CPU request completed during preparation: {:?}",
                result.app_response()
            ),
        }
    }

    fn produce_batches(coordinator: &mut WasmDistributedCoordinator, slice: usize) -> Vec<Vec<u8>> {
        let mut batches = Vec::new();
        for _ in 0..100_000 {
            match coordinator
                .advance_producer(slice, 16)
                .expect("CPU geometry producer")
            {
                WasmDistributedProducerAdvance::Pending
                | WasmDistributedProducerAdvance::Initialization(_) => {}
                WasmDistributedProducerAdvance::Batch(batch) => batches.push(batch),
                WasmDistributedProducerAdvance::Completed => return batches,
                WasmDistributedProducerAdvance::Cancelled => {
                    panic!("CPU geometry was unexpectedly cancelled")
                }
            }
        }
        panic!("bounded test source did not finish");
    }

    let mut source = coordinator(runtime, command);
    let expected_worker_count = source.worker_count();
    let batches = produce_batches(&mut source, slice);
    drop(source);

    let mut verifier = WasmDistributedVerifierRuntime::prepare(runtime, command)
        .expect("standalone distributed CPU verifier");
    let mut partials = Vec::new();
    for batch in &batches {
        let mut consumed = verifier.consume(batch).expect("CPU candidate batch");
        if let Some(partial) = consumed.partial.take() {
            partials.push(partial);
        }
        while consumed.has_pending_work {
            consumed = verifier.continue_work().expect("continue CPU worker task");
            if let Some(partial) = consumed.partial.take() {
                partials.push(partial);
            }
        }
    }
    let partial = verifier.finish().expect("final CPU worker partial");
    if !partial.is_empty() {
        partials.push(partial);
    }
    drop(verifier);

    let mut coordinator = coordinator(runtime, command);
    assert_eq!(coordinator.worker_count(), expected_worker_count);
    let reproduced_batches = produce_batches(&mut coordinator, slice);
    // Cooperative time slices can split the same stream at different packet
    // boundaries. Compare every decoded candidate, including its ordinal.
    if reproduced_batches != batches {
        let candidates =
            |batch: &Vec<u8>| decode_candidate_batch(batch).expect("CPU geometry packet");
        assert!(
            reproduced_batches
                .iter()
                .flat_map(candidates)
                .eq(batches.iter().flat_map(candidates)),
            "CPU candidate sequence changed between producers"
        );
    }
    for partial in partials {
        coordinator
            .absorb_partial(&partial)
            .expect("merge CPU worker partial");
    }
    coordinator
}
