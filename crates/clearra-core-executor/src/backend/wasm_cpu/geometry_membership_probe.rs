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
    let tree = std::env::var_os("CLEARRA_PROBE_TREE").is_some();
    assert!(
        !(create && tree),
        "tree replay requires existing reference files"
    );
    if create || tree {
        // Replay must have an independent baseline. The experiment switches
        // are read once per process, so run creation in its own invocation.
        if create {
            assert_ne!(
                std::env::var("CLEARRA_AB_ENTRY_GUARD").as_deref(),
                Ok("1"),
                "disable entry guards for the reference"
            );
            for key in ["CLEARRA_AB_LOW_FIRST", "CLEARRA_AB_ENTRY_MEMO"] {
                assert_eq!(
                    std::env::var(key).as_deref(),
                    Ok("0"),
                    "set {key}=0 for the reference"
                );
            }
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
        if tree {
            eprintln!("COMPILE {name} {compile:?}");
            let answers = std::fs::read(path.with_extension("answers")).unwrap();
            let data = std::fs::read(&path).unwrap();
            return compare(&problem, &catalog, &seeds, name, &answers, &data);
        }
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
    let mut buckets: [OutcomeCost; 3] = Default::default();
    let time = Instant::now();
    if costs {
        for c in &candidates {
            let before = verifier.work;
            let pruned = verifier.pruned;
            let start = Instant::now();
            let result = verifier.verify(c);
            let ns = start.elapsed().as_nanos();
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

#[derive(Clone, Copy, Debug, Default)]
pub(in super::super) struct Trial {
    limit: Option<usize>,
    defer_grounding: bool,
    through: u8,
    fixed: bool,
    budget: usize,
    checked: usize,
    rejected: usize,
    visits: usize,
}
impl Trial {
    // Cleared with the other verification bits on Append. Consecutive
    // Union nodes that select no new operation need only one check.
    const CHECKED: u8 = 8;

    pub(in super::super) fn finished(&self, raw: usize) -> bool {
        self.limit.is_some_and(|limit| raw >= limit)
    }

    fn fork(family: &GeometrySolutionFamily, task: &TraversalTask) -> bool {
        family
            .node(task.family)
            .is_some_and(|n| n.kind == FamilyNodeKind::Union)
    }

    pub(in super::super) fn defer(
        &self,
        family: &GeometrySolutionFamily,
        task: &TraversalTask,
    ) -> bool {
        // An Append or Product has only one next step. Check before
        // duplicating the current prefix or delivering a complete tiling.
        self.defer_grounding && task.depth < 15 && !Self::fork(family, task)
    }

    pub(in super::super) fn rejects_branch(
        &mut self,
        family: &GeometrySolutionFamily,
        task: &mut TraversalTask,
        catalog: &GeometryCatalog,
        rows: &[u32],
    ) -> bool {
        if self.through == 0
            || task.physical_prefix_state & (PREFIX_IMPOSSIBLE | Self::CHECKED) != 0
            || !(10..=self.through).contains(&task.depth)
            || !Self::fork(family, task)
        {
            return false;
        }
        task.physical_prefix_state |= Self::CHECKED;
        self.checked += 1;
        let mut search = Early {
            budget: self.budget,
            ..Early::default()
        };
        let possible = search.test(catalog, &rows[..usize::from(task.depth)], self.fixed);
        self.visits += self.budget - search.budget;
        self.rejected += usize::from(!possible);
        !possible
    }
}

// Project any real first seven locks onto just the selected operations.
// Fill all unknown cells for free. Even a deleted original row may
// support a later lock in this relaxation. A real support either had
// that immediate neighbor or cleared the row containing it earlier.
// Extra completed rows can only release more gaps. No spin is excluded.
#[derive(Default)]
struct Early {
    cells: [u64; 15],
    keys: [u8; 15],
    equal: [u16; 15],
    gaps: [u16; 15],
    failed: [u16; 32],
    budget: usize,
}

impl Early {
    fn test(&mut self, catalog: &GeometryCatalog, rows: &[u32], fixed: bool) -> bool {
        use super::super::super::prefix_dependency::DependencyCatalog;
        let mut board = (1 << 60) - 1;
        let mut kinds = [0u16; 7];
        let mut allowed = if fixed {
            1 << piece_index(PieceKind::O)
        } else {
            127
        };
        let mut present = 0u8;
        for (i, &id) in rows.iter().enumerate() {
            let row = catalog.skeleton(id);
            let k = piece_index(row.piece);
            kinds[k] |= 1 << i;
            present |= 1 << k;
            // P1 need not specify the lead, but a third copy determines it.
            if kinds[k].count_ones() == 3 {
                allowed &= 1 << k;
            }
            let (_, gaps) = catalog.deletion_edges(id);
            self.cells[i] = row.cells;
            self.gaps[i] = gaps as u16;
            self.keys[i] = 1 << k;
            board ^= row.cells;
        }
        for i in 0..rows.len() {
            self.equal[i] = kinds[self.keys[i].trailing_zeros() as usize];
        }
        let excess = rows.len() as u32 - present.count_ones();
        self.possible((1 << rows.len()) - 1, board, 0, 0, allowed, excess)
    }

    // The final eight contain a full bag and one extra piece. Their
    // selected subset can repeat at most once. Removing a lock from a
    // repeated kind reduces this excess by one, other locks by zero.
    // For one immutable prefix, rest determines every argument. Table
    // eviction loses only work, and exhaustion never rejects a prefix.
    fn possible(
        &mut self,
        rest: u16,
        board: u64,
        depth: usize,
        seen: u8,
        repeat: u8,
        excess: u32,
    ) -> bool {
        if excess <= 1 {
            return true;
        }
        if excess > 8 - depth as u32 {
            return false;
        }
        let slot = usize::from(rest.wrapping_mul(40503) >> 11);
        if self.failed[slot] == rest {
            return false;
        }
        if self.budget == 0 {
            return true;
        }
        self.budget -= 1;
        let support = (board << 10) | 1023;
        let deleted = super::super::super::symbolic_prefix_orders::full_rows_10(board);
        let mut q = rest;
        while q != 0 {
            let op = q.trailing_zeros() as usize;
            let bit = 1 << op;
            q &= q - 1;
            let key = self.keys[op];
            let again = seen & key != 0;
            if self.cells[op] & support == 0
                || self.gaps[op] & !deleted != 0
                || (again && repeat & key == 0)
            {
                continue;
            }
            let next = rest ^ bit;
            if self.possible(
                next,
                board | self.cells[op],
                depth + 1,
                seen | key,
                if again { 0 } else { repeat },
                excess - u32::from(next & self.equal[op] != 0),
            ) {
                return true;
            }
        }
        self.failed[slot] = rest;
        false
    }
}

// The same post-saturation query is used for fixed replay and for live
// traversal. Each timed pass owns a fresh workspace, including entry memo.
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

fn replay_seed(s: &FamilyEnumerator, trial: Trial) -> FamilyEnumerator {
    assert_eq!(s.prefix.mode, PhysicalPrefixMode::SkipSubtrees);
    assert_eq!(s.target_depth, 15);
    assert!(s.active_task.is_none() && s.prefix_counts.is_some());
    FamilyEnumerator {
        family: s.family.clone(),
        tasks: s.tasks.clone(),
        rows: s.rows,
        targets: s.targets.clone(),
        active_task: None,
        target_depth: s.target_depth,
        retained_limit_bytes: None,
        prefix: PhysicalPrefixSummary {
            mode: s.prefix.mode,
            trial,
            ..PhysicalPrefixSummary::default()
        },
        grounding: prefix_pruning::Grounding::default(),
        prefix_counts: s.prefix_counts.clone(),
        candidate_window: None,
        candidate_count: s.candidate_count,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Record {
    seed: usize,
    ordinal: usize,
    rows: [u32; 15],
    answer: u8,
}

fn compare(
    problem: &clearra_problem::SearchProblem,
    catalog: &GeometryCatalog,
    seeds: &[FamilyEnumerator],
    name: &str,
    baseline: &[u8],
    data: &[u8],
) {
    assert!(!baseline.is_empty() && baseline.len() <= SEEDS * PER_SEED);
    assert_eq!(data.len(), baseline.len() * BYTES);
    assert_eq!(catalog.initial_board(), 0);
    assert_eq!(catalog.required_cells(), (1 << 60) - 1);
    let mut limits: Vec<usize> = Vec::with_capacity(seeds.len());
    let mut expected: Vec<Record> = Vec::new();
    let modes = std::env::var("CLEARRA_PROBE_TREE").unwrap();
    for (run, mode) in modes.split(',').enumerate() {
        if run == 0 {
            assert_eq!(mode, "base", "start with a reference traversal");
        }
        let mut config = Trial {
            fixed: name == "OP7P7",
            budget: 32,
            ..Trial::default()
        };
        match mode {
            "base" | "single" => {}
            "fork" | "fork-single" => config.defer_grounding = true,
            "prefix" | "prefix-single" => config.through = 13,
            "deep" => {
                config.through = 13;
                config.budget = 128;
            }
            _ => panic!("unknown probe {mode}"),
        }
        // A zero budget retains the exact inventory but does no relaxed DFS.
        let cap = if mode.ends_with("single") { 0 } else { 128 };
        let mut reports = Vec::with_capacity(baseline.len());
        let mut checks = 0;
        let mut rejections = 0;
        let mut visits = 0;
        let mut ground = 0;
        let mut dependencies = 0;
        let mut overrun = 0;
        let t = Instant::now();
        let mut verifier = Verifier::new(problem, catalog, cap);
        for (index, s) in seeds.iter().enumerate() {
            config.limit = limits.get(index).copied();
            let mut seed = replay_seed(s, config);
            let start = reports.len();
            // Only the reference determines the raw window. More pruning
            // must never buy a different sample later in the same partition.
            while config.limit.map_or_else(
                || reports.len() - start < PER_SEED && seed.prefix.raw_candidates < 2_000_000_000,
                |n| seed.prefix.raw_candidates < n,
            ) {
                match seed.next_physical_candidate(catalog).unwrap() {
                    FamilyEnumerationAdvance::Pending => {}
                    FamilyEnumerationAdvance::Complete => break,
                    FamilyEnumerationAdvance::Candidate(c) => {
                        reports.push(Record {
                            seed: index,
                            ordinal: seed.prefix.last_original_ordinal.unwrap(),
                            rows: c.row_ids().try_into().unwrap(),
                            answer: verifier.verify(&c),
                        });
                    }
                }
            }
            if let Some(limit) = config.limit {
                // A proved-negative subtree may straddle the limit. Do not
                // credit any extra weight to the matched traversal.
                overrun += seed.prefix.raw_candidates.checked_sub(limit).unwrap();
            } else {
                assert_eq!(run, 0);
                limits.push(seed.prefix.raw_candidates);
            }
            ground += seed.prefix.stats.first_clear_checks;
            dependencies += seed.prefix.stats.dependency_checks;
            checks += seed.prefix.trial.checked;
            rejections += seed.prefix.trial.rejected;
            visits += seed.prefix.trial.visits;
        }
        let ms = t.elapsed().as_secs_f64() * 1000.;
        let passed = reports.iter().filter(|r| r.answer != 0).count();
        if run == 0 {
            assert_eq!(reports.len(), baseline.len());
            for ((r, &answer), b) in reports.iter().zip(baseline).zip(data.chunks_exact(BYTES)) {
                assert_eq!(r.answer, answer);
                assert_eq!(r.rows, decode(b));
            }
        } else {
            let mut kept = reports.iter().peekable();
            for r in &expected {
                if kept.peek() == Some(&r) {
                    kept.next();
                } else {
                    assert!(
                        config.through != 0 && r.answer == 0,
                        "unexpected omission or mismatch {r:?}"
                    );
                }
            }
            assert!(kept.next().is_none());
        }
        eprintln!(
            "TREE {}",
            serde_json::json!({
                "case":name,"ms":ms,"mode":mode,"checks":checks,"reject":rejections,"visits":visits,
                "emitted":reports.len(),"pruned":verifier.pruned,"exact":reports.len()-verifier.pruned,
                "pass":passed,"states":verifier.work.represented_prefixes,"reverse":verifier.work.pose.attempted_relations,
                "raw":limits.iter().sum::<usize>(),"overrun":overrun,"ground":ground,"dependencies":dependencies,
            })
        );
        if run == 0 {
            expected = reports;
        }
    }
}

fn decode(bytes: &[u8]) -> [u32; 15] {
    std::array::from_fn(|i| u32::from(u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]])))
}
