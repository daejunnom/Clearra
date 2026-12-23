//! Bounded, deterministic diagnostic. Replay exactly the same ordered
//! candidates across processes, including negatives, after queue saturation.
//! The sample is not a coverage answer or a runtime extrapolation.
use super::super::super::{
    grounded_cut::{decide, Decision},
    packing_hold_projection,
    reachability::ReachabilityWorkspace,
    supply_cut::SupplyCut,
    symbolic_prefix_orders::{SourcePrefixConstraint, SymbolicPrefixOrders, SymbolicPrefixWork},
};
use super::*;
use sha2::{Digest, Sha256};
use std::{io::Write, time::Instant};
const PER_SEED: usize = 768;
const SEEDS: usize = 1152;
const BYTES: usize = 30;

#[test]
#[ignore = "supervised OP7P7 / P1P7P7 fixed-candidate cost comparison"]
fn fixed_membership_probe() {
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_PROFILE").as_deref(),
        Ok("benchmark-search")
    );
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_SUPERVISED").as_deref(),
        Ok("1")
    );
    let fixed = match std::env::var("CLEARRA_PROBE_SOURCE").as_deref() {
        Ok("P1P7P7") => false,
        Ok("OP7P7") => true,
        _ => panic!("set CLEARRA_PROBE_SOURCE to OP7P7 or P1P7P7"),
    };
    let name = if fixed { "OP7P7" } else { "P1P7P7" };
    let problem = full_bag_problem(name);
    let catalog = GeometryCatalog::compile(&problem).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/research");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join(format!("probe-{name}.bin"));
    let create = std::env::var("CLEARRA_PROBE_CREATE").as_deref() == Ok("1");
    if create {
        // Replay must have an independent baseline. The experiment switches
        // are read once per process, so run creation in its own invocation.
        for key in ["CLEARRA_AB_LOW_FIRST", "CLEARRA_AB_ENTRY_MEMO"] {
            assert_eq!(
                std::env::var(key).as_deref(),
                Ok("0"),
                "set {key}=0 for the reference"
            );
        }
        let t = Instant::now();
        let universe = problem.piece_source().materialized_universe().unwrap();
        let family = universe.packing_multiset_family_for_execution(
            15,
            problem.initial_hold(),
            true,
            packing_hold_projection(&problem),
        );
        let (targets, _) = compile_target_groups(universe, &family, false).unwrap();
        let mut compiler = FamilyCompiler::new(catalog.required_cells(), targets.into());
        loop {
            match compiler.advance(&catalog) {
                CompileAdvance::Pending => {}
                CompileAdvance::Complete => break,
                CompileAdvance::ResourceIncomplete => panic!("geometry refused"),
            }
        }
        let mut counts = None;
        let (mut root, weight) = FamilyEnumerator::from_completed_family(
            compiler.targets,
            compiler.family,
            compiler.root_family,
            15,
            Some(&mut counts),
        );
        drop(compiler.residual_memo);
        assert_eq!(
            weight,
            Some(if fixed {
                17_908_756_157_184
            } else {
                247_794_216_021_372
            })
        );
        root.prefix.mode = PhysicalPrefixMode::SkipSubtrees;
        let (seeds, _) = root
            .into_parallel_enumerators(SEEDS, counts.unwrap())
            .unwrap();
        let compile = t.elapsed();
        let t = Instant::now();
        let mut raw = 0;
        let mut data = Vec::new();
        for mut seed in seeds {
            let mut emitted = 0;
            while emitted < PER_SEED && seed.prefix.raw_candidates < 2_000_000_000 {
                match seed.next_physical_candidate(&catalog).unwrap() {
                    FamilyEnumerationAdvance::Candidate(c) => {
                        for &id in c.row_ids() {
                            data.extend_from_slice(&u16::try_from(id).unwrap().to_le_bytes());
                        }
                        emitted += 1;
                    }
                    FamilyEnumerationAdvance::Pending => {}
                    FamilyEnumerationAdvance::Complete => break,
                }
            }
            raw += seed.prefix.raw_candidates;
        }
        let walk = t.elapsed();
        eprintln!(
            "sample compile={compile:?} walk={walk:?} raw={raw} rows={} sha={:x}",
            data.len() / BYTES,
            Sha256::digest(&data)
        );
        std::fs::File::create_new(&path)
            .unwrap()
            .write_all(&data)
            .unwrap();
    }
    assert!(std::fs::metadata(&path).unwrap().len() <= (SEEDS * PER_SEED * BYTES) as u64);
    let data = std::fs::read(&path).unwrap();
    assert!(!data.is_empty() && data.len() % BYTES == 0);
    let input = format!("{:x}", Sha256::digest(&data));
    let candidates: Vec<_> = data
        .chunks_exact(BYTES)
        .map(|bytes| {
            let rows: [u32; 15] = std::array::from_fn(|i| {
                u32::from(u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]))
            });
            GeometryCandidate::from_rows(&catalog, 0, &rows).unwrap()
        })
        .collect();
    let cut = SupplyCut::for_problem(&problem).unwrap();
    let budget = std::env::var("CLEARRA_PROBE_CUT").map_or(128, |n| n.parse().unwrap());
    let control = ExecutionControl::default();
    let mut work = SymbolicPrefixWork::default();
    let mut workspace = ReachabilityWorkspace::default();
    let mut results = Vec::with_capacity(candidates.len());
    let mut pruned = 0;
    let time = Instant::now();
    for c in &candidates {
        let (decision, inventory) = decide(&catalog, c, cut, false, budget);
        if decision == Decision::Impossible {
            pruned += 1;
            results.push(0u8);
            continue;
        }
        let constraint = SourcePrefixConstraint::for_candidate(&problem, inventory).unwrap();
        let exists = SymbolicPrefixOrders::certified_sparse_membership(
            &catalog,
            c,
            problem.kick_profile().profile_id(),
            &control,
            &mut workspace,
            &mut work,
            constraint,
        )
        .unwrap()
        .unwrap();
        results.push(u8::from(exists));
    }
    let ms = time.elapsed().as_secs_f64() * 1000.0;
    let reference = root.join(format!("probe-{name}.answers"));
    if create {
        std::fs::File::create_new(&reference)
            .unwrap()
            .write_all(&results)
            .unwrap();
    }
    let baseline = std::fs::read(reference).unwrap();
    assert_eq!(results.len(), baseline.len());
    assert_eq!(
        results.iter().zip(&baseline).position(|(a, b)| a != b),
        None,
        "first differing candidate"
    );
    eprintln!(
        "RESULT {}",
        serde_json::json!({
            "case": name, "ms": ms, "input": input, "n": results.len(),
            "success": results.iter().filter(|&&a| a != 0).count(),
            "pruned": pruned, "states": work.represented_prefixes,
            "guards": work.concrete_guards, "queries": work.target_operations,
            "reverse": work.pose.attempted_relations,
            "hash": format!("{:x}", Sha256::digest(&results)),
        })
    );
}
