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
        // Create the reference in a fresh process with movement reuse off.
        assert_eq!(
            std::env::var("CLEARRA_AB_ENTRY_GUARD").as_deref(),
            Ok("0"),
            "disable entry guards for the reference"
        );
        assert_eq!(
            std::env::var("CLEARRA_AB_ENTRY_MEMO").as_deref(),
            Ok("0"),
            "set CLEARRA_AB_ENTRY_MEMO=0 for the reference"
        );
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
            let rows = decode(bytes);
            GeometryCandidate::from_rows(&catalog, 0, &rows).unwrap()
        })
        .collect();
    let budget = std::env::var("CLEARRA_PROBE_CUT").map_or(128, |n| n.parse().unwrap());
    let mut verifier = Verifier::new(&problem, &catalog, budget);
    let mut results = Vec::with_capacity(candidates.len());
    let costs = std::env::var("CLEARRA_PROBE_COSTS").as_deref() == Ok("1");
    let mut earlier_candidates = 0u64;
    let mut buckets: [OutcomeCost; 3] = Default::default();
    let time = Instant::now();
    if costs {
        for c in &candidates {
            let before = verifier.work;
            let pruned = verifier.pruned;
            let start = Instant::now();
            let result = verifier.verify(c);
            let ns = start.elapsed().as_nanos();
            // A lower bound: if this candidate wrote no new physical
            // proof then every hit must come from an earlier candidate.
            if before.pose.attempted_relations == verifier.work.pose.attempted_relations {
                earlier_candidates += verifier.work.pose.reused_lanes - before.pose.reused_lanes;
            }
            let [cut, failed, success] = &mut buckets;
            let bucket = if pruned != verifier.pruned {
                cut
            } else if result == 0 {
                failed
            } else {
                success
            };
            bucket.ns += ns;
            bucket
                .states
                .push(verifier.work.represented_prefixes - before.represented_prefixes);
            bucket.guards += verifier.work.concrete_guards - before.concrete_guards;
            bucket.queries += verifier.work.target_operations - before.target_operations;
            bucket.reverse +=
                verifier.work.pose.attempted_relations - before.pose.attempted_relations;
            results.push(result);
        }
    } else {
        for c in &candidates {
            results.push(verifier.verify(c));
        }
    }
    let ms = time.elapsed().as_secs_f64() * 1000.0;
    let Verifier { work, pruned, .. } = verifier;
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
    if costs {
        let [cut, failed, success] = buckets;
        assert_eq!(pruned, cut.states.len());
        assert_eq!(
            results.len(),
            pruned + failed.states.len() + success.states.len()
        );
        eprintln!(
            "COSTS {}",
            serde_json::json!({
                "hits_from_prior_candidates_lower_bound": earlier_candidates,
                "case": name, "cut_failure": cut.report(), "exact_failure": failed.report(),
                "success": success.report(),
            })
        );
    }
    eprintln!(
        "RESULT {}",
        serde_json::json!({
            "case": name, "ms": ms, "input": input, "n": results.len(),
            "success": results.iter().filter(|&&a| a != 0).count(),
            "pruned": pruned, "states": work.represented_prefixes,
            "guards": work.concrete_guards, "queries": work.target_operations,
            "reverse": work.pose.attempted_relations,
            "reuse_hits": work.pose.reused_lanes,
            "frontier": work.pose.worklist_pops, "kick_terms": work.pose.ordered_kick_terms,
            "pose_lanes": work.pose.reached_pose_lanes,
            "hash": format!("{:x}", Sha256::digest(&results)),
        })
    );
}

// Each sample covers the whole verifier call, including the grounded cut.
// Subset counters cover only the subsequent exact search. Sort after timing.
#[derive(Default)]
struct OutcomeCost {
    ns: u128,
    states: Vec<u64>,
    guards: usize,
    queries: usize,
    reverse: u64,
}

impl OutcomeCost {
    fn report(mut self) -> serde_json::Value {
        self.states.sort_unstable();
        let n = self.states.len();
        let top = n.div_ceil(100);
        serde_json::json!({
            "n": n, "ns": self.ns, "states": self.states.iter().sum::<u64>(),
            "guards": self.guards, "queries": self.queries, "reverse": self.reverse,
            "top_1pct_states": self.states[n - top..].iter().sum::<u64>(),
            "max_states": self.states.last(),
        })
    }
}

// Each timed replay owns a fresh workspace, including the entry memo.
struct Verifier<'a> {
    problem: &'a clearra_problem::SearchProblem,
    catalog: &'a GeometryCatalog,
    cut: SupplyCut,
    control: ExecutionControl,
    work: SymbolicPrefixWork,
    workspace: ReachabilityWorkspace,
    budget: usize,
    pruned: usize,
}
impl<'a> Verifier<'a> {
    fn new(
        problem: &'a clearra_problem::SearchProblem,
        catalog: &'a GeometryCatalog,
        budget: usize,
    ) -> Self {
        Self {
            problem,
            catalog,
            cut: SupplyCut::for_problem(problem).unwrap(),
            budget,
            control: ExecutionControl::default(),
            work: SymbolicPrefixWork::default(),
            workspace: ReachabilityWorkspace::default(),
            pruned: 0,
        }
    }
    fn verify(&mut self, c: &GeometryCandidate) -> u8 {
        let (decision, inventory) = decide(self.catalog, c, self.cut, false, self.budget);
        if decision == Decision::Impossible {
            self.pruned += 1;
            return 0;
        }
        let constraint = SourcePrefixConstraint::for_candidate(self.problem, inventory).unwrap();
        u8::from(
            SymbolicPrefixOrders::certified_sparse_membership(
                self.catalog,
                c,
                self.problem.kick_profile().profile_id(),
                &self.control,
                &mut self.workspace,
                &mut self.work,
                constraint,
            )
            .unwrap()
            .unwrap(),
        )
    }
}

fn decode(bytes: &[u8]) -> [u32; 15] {
    std::array::from_fn(|i| u32::from(u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]])))
}
