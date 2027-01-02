//! A final field is the equivalence class, not a particular coloring.
//! Only a concrete, unreflected board may be used as a successor.
use super::*;

type Physical = (Board, u32, u8, bool);
type Rank = [u16; KINDS];

#[derive(Default)]
struct Shard {
    // Publishing a result is independent of which DFS ordinal arrived
    // first. Only the earliest ordinal can be emitted by the coordinator.
    proofs: HashMap<Board, Arc<std::sync::OnceLock<Option<Box<Candidate>>>>>,
    prefixes: HashMap<Physical, Rank>,
    ends: HashMap<Board, Rank>,
}

// One table per (start, pins, progress, lines, entry, seed queue).
// A cursor and held kind are recovered from used and hold_empty for
// this single permutation. Deleted labels still matter with a pinned slot.
#[derive(Default)]
pub(super) struct Memo([Mutex<Shard>; 32]);

// An ordered listing may have to replay an earlier occurrence. In a
// hybrid scan only the first owner needs to expand the state. Its visit
// or proof runs to completion before a lease can yield. A checkpoint
// retains every unfinished continuation, never a bare claim.
fn claim_field<K: std::hash::Hash + Eq>(
    map: &mut HashMap<K, Rank>, key: K, at: Ordinal, first_ready: bool,
) -> bool {
    let rank: Rank = at.0[..KINDS].try_into().unwrap();
    if map.len() >= (if first_ready { 1792 } else { 2048 }) { map.clear(); }
    match map.entry(key) {
        std::collections::hash_map::Entry::Occupied(mut v) => {
            if first_ready || *v.get() <= rank { return false; }
            v.insert(rank);
        }
        std::collections::hash_map::Entry::Vacant(v) => { v.insert(rank); }
    }
    true
}

impl Memo {
    fn shard(&self, board: &Board) -> std::sync::MutexGuard<'_, Shard> {
        let mix = board.iter().rev().fold(0u32, |x, &y| x.rotate_left(7) ^ u32::from(y));
        self.0[(mix.wrapping_mul(0x9e3779b9) >> 27) as usize].lock().unwrap()
    }

    pub(super) fn prefix(&self, state: &State, labels: u32, first_ready: bool) -> bool {
        let b = state.pos.board;
        let key = (b, labels, state.used as u8, state.supply.hold_empty);
        claim_field(&mut self.shard(&b).prefixes, key, state.draft.order, first_ready)
    }

    pub(super) fn cool(&self) {
        for shard in &self.0 { *shard.lock().unwrap() = Shard::default(); }
    }
}

fn merge(dst: &mut Coverage, source: &Coverage) -> bool {
    let mut changed = false;
    for (a, &b) in dst.iter_mut().flatten().flatten().zip(source.iter().flatten().flatten()) {
        changed |= b & !*a != 0;
        *a |= b;
    }
    changed
}

fn restrict(g: &mut Graph, plan: &Plan, target: Board) -> bool {
    // Earlier fortieth singles are absorbing, never transitions. A shorter
    // stop cannot witness this particular field (cell conservation).
    let used = plan.slots.iter().enumerate().fold(0, |v, (i,s)| v | (usize::from(s.is_some()) << i));
    for (i, n) in g.iter_mut().enumerate() {
        n.accepting &= i == used && n.board == target;
    }
    g[used].accepting
}

/// Exact four-channel coverage, including failed fields. The certificate
/// needs only diagrams contributing at least one new (entry,exit,rank) bit.
pub fn field_coverage(template: &Plan, target: Board) -> Result<(Coverage, Vec<Plan>), String> {
    coverage_with_layouts::<false>(template, target)
}

/// Retain even redundant successes. A layout can prove a new spin order
/// on a queue already covered by a different layout.
pub fn field_layouts(template: &Plan, target: Board) -> Result<(Coverage, Vec<Plan>), String> {
    coverage_with_layouts::<true>(template, target)
}

fn coverage_with_layouts<const KEEP_ALL: bool>(
    template: &Plan, target: Board,
) -> Result<(Coverage, Vec<Plan>), String> {
    bag::validate(template, true)?;
    validate_board(&target)?;
    let mut pins = template.clone();
    for slot in pins.slots.iter_mut().flatten() { slot.sort_unstable(); }
    let mut cache = Cache::default();
    Ok(collect::<KEEP_ALL>(&pins, target, None, &mut cache, None))
}

// Start at the declared endpoint. Propagate only edges that could
// geometrically land and leave a viable suffix. Spawn, ordered kicks,
// actual last rotation and supply are still checked by the exact graph.
pub(super) fn suffix(plan: &Plan, orders: Option<&mut crate::spin_order::SpinOrders>) -> [u8; ALL + 1] {
    let goal = plan.slots.iter().enumerate()
        .fold(0usize, |m, (i,c)| m | (usize::from(c.is_some()) << i));
    let mut edges = [0u8; ALL + 1];
    let mut live = [0u8; ALL + 1];
    let mut cuts = [0u8; ALL + 1];
    cuts[goal] = plan.lines as u8;
    for p in bits(goal) { live[goal ^ (1 << p)] |= 1 << p; }
    for used in (0..goal).rev() {
        if live[used] == 0 { continue; }
        let Some(pos) = Position::subset(plan, used) else { continue; };
        if plan.terminal() && pos.done() == plan.lines { continue; }
        cuts[used] = pos.done() as u8;
        for p in bits(live[used] as usize) {
            let diff = cuts[used | 1 << p] - cuts[used];
            if diff > 1 { continue; }
            let Some(cells) = bag::project(plan.slots[p].unwrap(), pos.deleted) else { continue; };
            if physics::possible_lock(&pos.board, p, cells, diff == 1) {
                edges[used] |= 1 << p;
            }
        }
        if edges[used] != 0 {
            for p in bits(used) { live[used ^ (1 << p)] |= 1 << p; }
        }
    }
    if let Some(orders) = orders {
        orders.include_suffix(&edges, &cuts);
    }
    edges
}

// Only the hybrid scheduler consumes an exit set without reporting
// candidate masks. A required H entry makes an E-only exit impossible.
// For E alone a second singleton exit can still appear. For the last
// bag every successful exit terminates, so no such distinction remains.
fn settled(c: &Coverage, entries: Modes, terminal: bool) -> bool {
    if terminal { return universal(c, entries, Modes::Both); }
    universal(c, entries, Modes::Held)
        && (entries != Modes::Empty || universal(c, entries, Modes::Empty))
}

fn collect<const KEEP_ALL: bool>(
    template: &Plan, target: Board, root: Option<&Openings>, cache: &mut Cache,
    exits_only: Option<Modes>,
) -> (Coverage, Vec<Plan>) {
    let mut combined = [[[0; WORDS]; 2]; 2];
    let mut variants = Vec::new();
    let mut layouts = Vec::new();
    let mut starts = 0usize;
    restore::each(template, target, &mut |p| {
        if !bounds::incidence(p) {
            cache.stats.incidence_cuts += 1;
            return false;
        }
        if let Some(root) = root {
            let mut first = 0;
            for (i, slot) in p.slots.iter().enumerate() {
                if slot.is_some_and(|s| root.by_kind[i].contains_key(&s)) { first |= 1 << i; }
            }
            if first == 0 { return false; }
            starts |= first;
        }
        layouts.push(p.clone());
        false
    });
    // Whichever two kinds occur first, at least one must be playable.
    // Crucially take the union across ALL histories before this test.
    if root.is_some() && starts.count_ones() < 6 {
        cache.stats.opening_cuts += 1;
        return (combined, variants);
    }
    if let Some(root) = root.filter(|_| !template.terminal()) {
        // If the first three draws are a,b,c then the first two locks
        // must be ab,ba,ac or bc. Quantify over the union, never require
        // an individual assignment to satisfy all triples.
        let mut second = [0usize; KINDS];
        for plan in &layouts {
            for a in bits(starts) {
                let Some(pos) = root.by_kind[a].get(&plan.slots[a].unwrap()) else { continue; };
                for b in bits(ALL & !(second[a] | 1 << a)) {
                    if pos.allows(cache, b, plan.slots[b].unwrap(), plan, template.slots[b].is_some()) {
                        second[a] |= 1 << b;
                    }
                }
            }
        }
        for a in 1..KINDS {
            for b in 0..a {
                let pair = (1 << a) | (1 << b);
                let moves = second[a] | second[b];
                if moves & pair == 0 && ALL & !(moves | pair) != 0 {
                    cache.stats.order_cuts += 1;
                    return (combined, variants);
                }
            }
        }
        if layouts.len() == 1 {
            // On a singleton class existing fixed-plan proofs are sound.
            let p = &layouts[0];
            let gaps = p.slots.iter().flatten().fold(0, |m, &s| m | bounds::skipped(s));
            if !bounds::possible_wait(p, gaps) {
                cache.stats.wait_cuts += 1;
                return (combined, variants);
            }
            let mut prefix = Prefix::default();
            for i in 0..KINDS {
                if !prefix.add(p, i, root, cache) { return (combined, variants); }
            }
            if !prefix.possible_orders(p, cache) {
                cache.stats.order_cuts += 1;
                return (combined, variants);
            }
        }
    }
    // Only universal discovery can discard a partial coverage. For an
    // ordinary three-single bag, project all plausible spin orders onto
    // the actual P7 supply before compiling costly physical witnesses.
    // Keep each computed suffix. Once the blocking constraints cycle,
    // later variants cannot make them acyclic again.
    let mut prepared = Vec::new();
    if root.is_some() && template.lines == 3 && !template.terminal() {
        let mut orders = crate::spin_order::SpinOrders::default();
        let possible = layouts.iter().any(|plan| {
            prepared.push(suffix(plan, Some(&mut orders)));
            orders.missing_queue().is_none()
        });
        if !possible {
            cache.stats.spin_order_cuts += 1;
            return (combined, variants);
        }
    }
    let mut prepared = prepared.into_iter();
    for plan in layouts {
        let allowed = prepared.next().unwrap_or_else(|| suffix(&plan, None));
        if allowed[0] == 0 { continue; }
        let mut g = bag::compile_allowed(&plan, &allowed, |b,p,c| cache.lock(b,p,c))
            .expect("restorations use disjoint slots");
        if !restrict(&mut g, &plan, target) { continue; }
        cache.stats.verified += 1;
        let bits = verify(&g);
        let improved = merge(&mut combined, &bits);
        if improved || (KEEP_ALL && bits.iter().flatten().flatten().any(|&v| v != 0)) {
            variants.push(plan);
            // H -> E is impossible. Do not stop merely on a complete
            // union: a second independent exit may still become universal.
            if exits_only.is_some_and(|entries| settled(&combined, entries, template.terminal())) {
                break;
            }
            if !KEEP_ALL && [(E,E),(E,H),(H,H)].iter().all(|&(a,b)| count(&combined[a][b]) == RANKS) {
                break;
            }
        }
    }
    (combined, variants)
}

pub fn audit_field(plans: &[Plan], target: Board, coverage: &Coverage) -> Result<usize,String> {
    let first = plans.first();
    let mut combined = [[[0; WORDS]; 2]; 2];
    let mut replays = 0;
    for plan in plans {
        if first.is_some_and(|p| (p.start, p.lines, p.progress) != (plan.start, plan.lines, plan.progress)) {
            return Err("different field contexts".into());
        }
        let mut g = compile(plan)?;
        if !restrict(&mut g, plan, target) { return Err("wrong endpoint".into()); }
        let bits = verify(&g);
        replays += audit(plan, &g, &bits)?;
        merge(&mut combined, &bits);
    }
    if combined != *coverage { return Err("wrong field coverage".into()); }
    Ok(replays)
}

impl Generator {
    pub(super) fn probe_field(&mut self, d: Draft) -> Option<Candidate> {
        let seed = Plan { slots: d.slots, ..self.template };
        let end = Position::subset(&seed, d.prefix.known)?;
        let target = end.board;
        let memo = self.fields.as_ref().unwrap();
        let proof = {
            let mut shard = memo.shard(&target);
            if !claim_field(&mut shard.ends, target, d.order, self.exits_only) {
                self.cache.stats.repeated += 1;
                return None;
            }
            if self.exits_only {
                // No ordinal can preempt this owner. A later eviction
                // may repeat a proof, but never loses an unvisited end.
                drop(shard);
                return self.certify_field(target);
            }
            if shard.proofs.len() >= 256 { shard.proofs.clear(); }
            shard.proofs.entry(target).or_default().clone()
        };
        let mut reused = true;
        let result = proof.get_or_init(|| {
            reused = false;
            self.certify_field(target).map(Box::new)
        });
        self.cache.stats.proof_hits += u64::from(reused);
        result.as_deref().cloned()
    }

    pub(super) fn certify_field(&mut self, target: Board) -> Option<Candidate> {
        let (coverage, variants) = collect::<false>(
            &self.template, target, self.root.as_deref(), &mut self.cache,
            self.exits_only.then_some(self.entries),
        );
        if !universal(&coverage, self.entries, Modes::Both) { return None; }
        let exits = if self.template.terminal() { Vec::new() } else { minimal_exits(&coverage,self.entries) };
        self.cache.stats.emitted += 1;
        Some(Candidate {
            plan: variants[0].clone(), variants, coverage, exits, end_board: Some(target), stops: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str) -> Board {
        let mut b = [0; HEIGHT];
        for (y, row) in text.lines().rev().enumerate() {
            for (x, cell) in row.bytes().enumerate() {
                if cell == b'#' { b[y] |= 1 << x; }
            }
        }
        b
    }

    #[test]
    fn hybrid_claims_do_not_wait_for_an_earlier_ordinal() {
        let mut claims = HashMap::new();
        let late = Ordinal([2; KINDS * KINDS]);
        let early = Ordinal([1; KINDS * KINDS]);
        assert!(claim_field(&mut claims, 1, late, true));
        assert!(!claim_field(&mut claims, 1, early, true));
        assert!(claim_field(&mut claims, 2, late, false));
        assert!(claim_field(&mut claims, 2, early, false));
        assert!(!claim_field(&mut claims, 2, late, false));
    }

    #[test]
    fn only_irrevocable_exit_sets_can_stop_a_hybrid_proof() {
        let mut c = [[[0; WORDS]; 2]; 2];
        let full: Mask = std::array::from_fn(|i| if i+1 == WORDS {
            (1 << (RANKS % 64)) - 1
        } else { u64::MAX });
        c[H][H] = full;
        assert!(settled(&c, Modes::Held, false));
        assert!(!settled(&c, Modes::Both, false));
        c[E][H] = full;
        assert!(settled(&c, Modes::Both, false));
        assert!(!settled(&c, Modes::Empty, false));
        assert!(settled(&c, Modes::Empty, true));
        c[E][E] = full;
        assert!(settled(&c, Modes::Empty, false));
        assert_eq!(minimal_exits(&c, Modes::Empty), [Modes::Empty, Modes::Held]);
    }

    #[test]
    fn independent_replay_of_all_seven_parallel_bag_proofs() {
        use chain::{Hybrid, Outcome};
        use clearra_core_domain::execution_cancellation::CancellationToken;
        let ends: Vec<_> = include_str!("../../fixtures/hybrid-seven.txt").split("---\n").map(rows).collect();
        let mut guides = vec![Plan::default()];
        guides.extend(ends.iter().map(|&start| Plan { start, ..Plan::default() }));
        let mut s = Hybrid::new(0, Modes::Empty, guides, &[]).unwrap();
        assert_eq!(s.run(9, Some(7), CancellationToken::new(), None, Some(7)).unwrap(), Outcome::Pending);
        let prefix = s.prefix_with_workers(9).unwrap();
        assert_eq!(prefix.len(), 7);
        let mut entry = Modes::Empty;
        let mut board = [0; HEIGHT];
        let mut progress = 0;
        for ((hit, a, b), end) in prefix.into_iter().zip(ends) {
            assert_eq!((a, hit.plan.start, hit.plan.progress), (entry, board, progress));
            board = crate::field_proof::check_bag(&hit.variants, a, b).unwrap();
            assert_eq!(board, end);
            progress += hit.plan.lines;
            entry = b;
        }
        assert_eq!((progress, entry), (8, Modes::Held));
        assert_eq!(board.iter().map(|r| r.count_ones()).sum::<u32>(), 116);
    }

    #[test]
    fn empty_field_prefix_carries_the_required_hold_for_each_next_bag() {
        let prefix = include_str!("../../fixtures/field-prefix.txt");
        let ends: Vec<_> = prefix.split("---\n").map(rows).collect();
        assert_eq!(ends.len(), 3);
        let mut plan = Plan::default();
        for (i, target) in ends.into_iter().enumerate() {
            plan.lines = [1, 2, 1][i];
            let entry = if i == 0 { E } else { H };
            let (coverage, variants) = field_coverage(&plan, target).unwrap();
            assert_eq!(count(&coverage[entry][H]), RANKS);
            assert_eq!(audit_field(&variants, target, &coverage).unwrap(), [79344, 15786, 21336][i]);
            if i == 1 {
                let mut counts: Vec<_> = variants.iter()
                    .map(|p| count(&verify(&compile(p).unwrap())[H][H])).collect();
                counts.sort_unstable();
                assert_eq!(counts, [3528, 3840]);
            }
            plan.start = target;
            plan.progress += plan.lines;
        }
        assert_eq!(plan.progress, 4);
    }

    #[test]
    fn common_board_is_universal_only_after_combining_assignments() {
        let (start, end) = include_str!("../../fixtures/common-jl.txt").split_once("---\n").unwrap();
        let plan = Plan { start: rows(start), lines: 1, ..Plan::default() };
        let end = rows(end);
        let (coverage, variants) = field_coverage(&plan, end).unwrap();
        assert_eq!(variants.len(), 2);
        assert_ne!(variants[0].slots[5], variants[1].slots[5]);
        assert_ne!(variants[0].slots[6], variants[1].slots[6]);
        let mut slow = [[[0; WORDS]; 2]; 2];
        let mut hits = Vec::new();
        // Do not use incidence, openings, prefix/suffix cuts, cached locks
        // or the bit-parallel queue verifier for this reference.
        restore::each(&plan, end, &mut |p| {
            let mut graph = compile(p).unwrap();
            if restrict(&mut graph, p, end) {
                let bits = reference(&graph);
                let n = count(&accepted(&bits[E], Modes::Both));
                if n > 0 { hits.push(n); }
                merge(&mut slow, &bits);
            }
            false
        });
        assert_eq!(hits, [4424, 4424]);
        assert_eq!(coverage, slow);
        assert_eq!(count(&coverage[E][E]), 2940);
        assert_eq!(count(&coverage[E][H]), RANKS);
        assert_eq!(count(&coverage[H][H]), RANKS);
        assert_eq!(audit_field(&variants, end, &coverage).unwrap(), 20636);

        let sample = |workers| {
            let mut out = Vec::new();
            let (result, _) = chain::enumerate_fields(plan.clone(), Modes::Both, workers, None, &mut |c| {
                out.push((c.end_board.unwrap(), c.variants.clone(), c.coverage));
                Ok(out.len() == 3)
            }).unwrap();
            assert_eq!(result, chain::Outcome::Limit);
            out
        };
        let serial = sample(1);
        assert_eq!(serial[0], (end, variants, coverage));
        assert_eq!(serial, sample(9));

        let mut dfs = chain::Search::fields(0, Modes::Both, vec![plan]).unwrap();
        for _ in 0..100 {
            assert_eq!(dfs.advance(1, Some(64)).unwrap(), chain::Outcome::Pending);
            if dfs.current_candidates().next().is_some() { break; }
        }
        let bytes = dfs.snapshot().unwrap();
        let mut resumed = chain::Search::restore(&bytes).unwrap();
        assert_eq!(resumed.advance(9, Some(1)).unwrap(), chain::Outcome::Pending);
        let (hit, entry, exit) = resumed.current_candidates().next().unwrap();
        assert_eq!((entry, exit), (Modes::Both, Modes::Held));
        assert_eq!(hit.variants, serial[0].1);
        assert_eq!(hit.end_board, Some(end));
        assert_eq!(hit.coverage, coverage);
    }
}
