//! Optional diagnostics. Keep order evidence separate for every fixed
//! placement. Only merge complete executions for a common end field.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

type Order = [usize; 3];
type Orders = BTreeMap<Order, Coverage>;
const EMPTY: Coverage = [[[0; WORDS]; 2]; 2];

fn union(dst: &mut Coverage, src: &Coverage) {
    for (to, from) in dst.iter_mut().flatten().flatten().zip(src.iter().flatten().flatten()) {
        *to |= *from;
    }
}

// Enumerate physical orders before imposing supply. All seven kinds must
// lock even when the third single occurs before the seventh placement.
fn collect(g: &Graph, used: usize, order: Order, out: &mut BTreeSet<Order>) {
    let node = &g[used];
    if node.accepting {
        out.insert(order);
        return;
    }
    for (p, edge) in node.edges.iter().enumerate() {
        let Some(lock) = edge else { continue; };
        let mut next = order;
        if lock.cleared.is_some() {
            next[node.deleted.count_ones() as usize] = p;
        }
        collect(g, used | (1 << p), next, out);
    }
}

fn classify(plan: &Plan, g: &Graph, check: bool) -> Result<Orders, String> {
    let mut physical = BTreeSet::new();
    collect(g, 0, [0; 3], &mut physical);
    let mut orders = Orders::new();
    for order in physical {
        let mut restricted = g.clone();
        for node in &mut restricted {
            let next = node.deleted.count_ones() as usize;
            for (p, edge) in node.edges.iter_mut().enumerate() {
                if edge.as_ref().is_some_and(|l| l.cleared.is_some()) && p != order[next] {
                    *edge = None;
                }
            }
        }
        let coverage = verify(&restricted);
        if check { audit(plan, &restricted, &coverage)?; }
        orders.insert(order, coverage);
    }
    Ok(orders)
}

fn print_group(label: &str, bits: &Coverage, entries: Modes, exits: Modes) {
    for &m in entries.indices() {
        print!("{label} ");
        print_counts(bits, m, exits);
    }
}

fn report(orders: &Orders, expected: &Coverage, entries: Modes, exits: Modes) -> Result<(), String> {
    let mut triples = BTreeMap::new();
    let mut pairs = BTreeMap::new();
    let mut combined = EMPTY;
    for (&order, bits) in orders {
        let mut letters = order.map(|p| PIECES[p] as char);
        let word: String = letters.iter().collect();
        print_group(&format!("order={word}"), bits, entries, exits);
        let last = letters[2];
        letters.sort_unstable();
        let triple: String = letters.iter().collect();
        union(pairs.entry((triple.clone(), last)).or_insert(EMPTY), bits);
        union(triples.entry(triple).or_insert(EMPTY), bits);
        union(&mut combined, bits);
    }
    if &combined != expected { return Err("spin orders disagree with full coverage".into()); }
    for ((triple, last), bits) in pairs {
        print_group(&format!("triple={triple} last={last}"), &bits, entries, exits);
    }
    for (triple, bits) in triples {
        print_group(&format!("triple={triple} last=any"), &bits, entries, exits);
    }
    print_group("all_orders", &combined, entries, exits);
    Ok(())
}

pub(super) fn fixed(
    plan: &Plan, g: &Graph, coverage: &Coverage, entries: Modes, exits: Modes, check: bool,
) -> Result<(), String> {
    println!("scope=fixed");
    report(&classify(plan, g, check)?, coverage, entries, exits)
}

pub(super) fn field(
    plans: &[Plan], coverage: &Coverage, entries: Modes, exits: Modes, check: bool,
) -> Result<(), String> {
    let mut combined = Orders::new();
    for (i, plan) in plans.iter().enumerate() {
        let graph = compile(plan)?;
        let orders = classify(plan, &graph, check)?;
        println!("scope=fixed variant={}", i + 1);
        print_plan(plan);
        report(&orders, &verify(&graph), entries, exits)?;
        for (order, bits) in orders {
            union(combined.entry(order).or_insert(EMPTY), &bits);
        }
    }
    println!("scope=field layouts={}", plans.len());
    report(&combined, coverage, entries, exits)
}
