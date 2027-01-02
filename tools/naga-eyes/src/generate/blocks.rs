//! Propose compact common fields by swapping a group of three pieces.
//! This proposal family supplements the full scanner. No failed suggestion is a cut.
use super::*;
use clearra_core_domain::piece::rotation::RotationState;
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
use std::{collections::BTreeMap, sync::LazyLock};

const FULL: u16 = 1023;
const COLUMN: u64 = 1 | 1 << 10 | 1 << 20 | 1 << 30;
const BOX: u64 = COLUMN * 15;

#[derive(Default)]
struct Forms {
    starts: usize,
    all: Vec<[u64;3]>,
}

struct Block {
    kinds: usize,
    mask: u64,
    forms: Vec<[u64;3]>,
}

// Each rotation fits a 4 x 4 SRS box. Encode four rows at field stride
// so a whole alternate decomposition translates by a single shift.
static BLOCKS: LazyLock<Vec<Block>> = LazyLock::new(|| {
    let registry = standard_tetromino_registry();
    let moves: [Vec<u64>;KINDS] = std::array::from_fn(|i| {
        let piece = registry.get(kind(i)).unwrap();
        let mut masks = vec![];
        for r in RotationState::ALL {
            let cells = piece.shape(r).cells();
            let x0 = cells.iter().map(|c| c.x()).min().unwrap();
            let y0 = cells.iter().map(|c| c.y()).min().unwrap();
            let mask = cells.iter().fold(0u64,|m,c|m | (1 << ((c.x()-x0)+10*(c.y()-y0))));
            for y in 0..4 {
                for x in 0..4 {
                    let placed = mask << (10*y+x);
                    if placed & !BOX == 0 && !masks.contains(&placed) {
                        masks.push(placed);
                    }
                }
            }
        }
        masks
    });
    let mut out = vec![];
    for kinds in (1..=ALL).filter(|k|k.count_ones()==3) {
        let ids: Vec<_> = bits(kinds).collect();
        let mut shapes = BTreeMap::<u64,Forms>::new();
        for &a in &moves[ids[0]] {
            for &b in &moves[ids[1]] {
                if a & b != 0 {continue;}
                for &c in &moves[ids[2]] {
                    let mask = a|b|c;
                    if c & (a|b) != 0 || mask & COLUMN == 0 || mask & 1023 == 0 { continue; }
                    let group = shapes.entry(mask).or_default();
                    let form = [a,b,c];
                    for (i, &p) in form.iter().enumerate() {
                        if p & 1023 != 0 { group.starts |= 1<<i; }
                    }
                    group.all.push(form);
                }
            }
        }
        for (mask, group) in shapes {
            if group.starts != 7 || !(0..3).all(|i|group.all.iter().any(|p|p[i]!=group.all[0][i])) {
                continue;
            }
            let width = (0..4).map(|y| 64-((mask>>(10*y))&1023).leading_zeros()).max().unwrap();
            for x in 0..=10-width {
                out.push(Block { kinds,mask:mask<<x,
                    forms:group.all.iter().map(|v|v.map(|m|m<<x)).collect() });
            }
        }
    }
    out
});

fn mask(slot: Cells, base: usize) -> Option<u64> {
    let mut m=0;
    for (x,y) in slot {
        let y=y as usize;
        if !(base..base+4).contains(&y) { return None; }
        m |= 1 << (10*(y-base)+x as usize);
    }
    Some(m)
}

// The first spin clears a surface row. Pack the row immediately above
// with a transformable block and the three remaining independent locks.
// A last spin completing the new row must be geometrically supported.
pub(super) fn propose(start: Board, h: usize, root: &Openings) -> Vec<Board> {
    if h==0 || h+4>HEIGHT {return vec![];}
    let singles:Vec<_> = (0..KINDS).flat_map(|p|root.targets[p].iter().map(move |&s|(p,s)))
        .filter(|&(_,s)| {
            let gap = FULL ^ start[h-1];
            s.iter().filter(|&&(_,y)|y as usize==h-1).fold(0u16,|m,&(x,_)|m|1<<x)==gap
                && s.iter().all(|&(_,y)|y as usize>=h-1)
        }).collect();
    if singles.is_empty(){return vec![];}
    let starters: [Vec<(u64,Cells)>; KINDS] = std::array::from_fn(|i| {
        root.targets[i].iter().filter_map(|&s|Some((mask(s,h)?,s))).collect()
    });
    let mut proposals = std::collections::BTreeSet::new();
    for (p, first) in singles {
        let mut floor = 0u64;
        for (x,y) in first { if y as usize>=h {floor |= 1 << (10*(y as usize-h)+x as usize);} }
        for block in BLOCKS.iter() {
            if block.kinds & (1<<p)!=0 || block.mask & floor!=0 { continue; }
            if !bits(block.kinds).enumerate().all(|(j,i)|block.forms.iter().any(|form|
                starters[i].iter().any(|&(m,_)|m==form[j]))) {continue;}
            let rest:Vec<_> = bits(ALL ^ block.kinds ^ (1<<p)).collect();
            for &(a,ac) in &starters[rest[0]] {
                if a & (floor|block.mask)!=0 {continue;}
                for &(b,bc) in &starters[rest[1]] {
                    if b & (floor|block.mask|a)!=0 {continue;}
                    let prior = floor|block.mask|a|b;
                    for &(c,cc) in &starters[rest[2]] {
                        let all = prior | c;
                        if c & prior != 0 || all & 1023!=1023 {continue;}
                        let mut target = start;
                        for j in 0..3 { target[h-1+j] = ((all>>(10*(j+1)))&1023) as u16; }
                        if target[h-1..h+2].contains(&FULL) || proposals.contains(&target) {continue;}
                        let mut lifted = start;
                        for j in 0..4 { lifted[h-1+j] = ((all>>(10*j))&1023) as u16; }
                        if [ac,bc,cc].into_iter().zip(&rest).any(|(cells,&piece)| {
                            let shifted = cells.map(|(x,y)|(x,y-1));
                            let mut before = lifted;
                            for (x,y) in shifted {before[y as usize] ^= 1<<x;}
                            physics::possible_lock(&before,piece,shifted,true)
                        }) { proposals.insert(target); }
                    }
                }
            }
        }
    }
    proposals.into_iter().collect()
}
