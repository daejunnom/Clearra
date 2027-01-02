//! Offline archive for an empty field, zero progress and empty initial hold.
//! Build with rustc --edition=2021 --extern clearra_ctk3=.../libclearra_ctk3.rlib
//! Run field-tree CANDIDATES.log NEW_DIRECTORY under a declared output root.
//! Supply the complete --list-fields stream through the matching checkpoint,
//! including earlier runs. Keep that checkpoint for the unvisited work.
//! Each bag TSV keeps the surviving tree. Node 0 is the implicit empty root.
//! CTK3 stores occupancy only. These records are not solution certificates.
#![forbid(unsafe_code)]
use clearra_ctk3::{decode_ctk3_exact, encode_ctk3, Ctk3Color, Ctk3Document, Ctk3Page};
use std::{collections::BTreeMap, env, fs, io::{BufRead, BufReader, BufWriter, Write}};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Node {
    bag: usize,
    generation: usize,
    parent: usize,
    progress: usize,
    hold: String,
    cells: usize,
    code: String,
}

#[derive(Default)]
struct Tree {
    generation: usize,
    nodes: Vec<Node>, // node id minus one
}

impl Tree {
    fn append(&mut self, line: &str) -> Result<()> {
        let field = |key: &str| line.split_ascii_whitespace()
            .find_map(|word| word.strip_prefix(key)).ok_or_else(|| format!("missing {key}"));
        let number = |key: &str| -> Result<usize> { Ok(field(key)?.parse()?) };
        if !line.starts_with("candidate ") && !line.starts_with("rollback ") { return Ok(()); }
        if number("generation=")? != self.generation { return Err("missing rollback or stale generation".into()); }
        if line.starts_with("rollback ") {
            let start = number("discard_from=")?;
            if !(1..=self.nodes.len()).contains(&start) { return Err("invalid rollback".into()); }
            self.nodes.truncate(start - 1);
            self.generation += 1;
            return Ok(());
        }
        let parent = number("parent=")?;
        let bag = number("bag=")?;
        let progress = number("progress=")?;
        let lines = number("lines=")?;
        let hold = field("entry=")?;
        if number("node=")? != self.nodes.len() + 1 || parent > self.nodes.len() {
            return Err("missing or repeated node".into());
        }
        let prev = parent.checked_sub(1).map(|i| &self.nodes[i]);
        if !(1..=3).contains(&lines) || bag != prev.map_or(1, |n| n.bag+1)
            || progress != prev.map_or(0, |n| n.progress)+lines || progress > 40
            || !matches!(hold, "Empty" | "Held" | "Both") {
            return Err("invalid bag boundary".into());
        }
        let text = line.split_once(" rows=[").and_then(|(_,s)|s.strip_suffix(']')).ok_or("invalid rows")?;
        let rows: Vec<u16> = text.split(',').map(|r| r.trim().parse()).collect::<std::result::Result<_, _>>()?;
        if rows.len() > 24 || rows.last() == Some(&0) || rows.iter().any(|&r| r >= 1023) {
            return Err("invalid ten-column end field".into());
        }
        let cells: usize = rows.iter().map(|r|r.count_ones() as usize).sum();
        let added = (cells + 10*lines).checked_sub(prev.map_or(0, |n| n.cells)).ok_or("lost cells")?;
        if !(4..=28).contains(&added) || added%4 != 0 || (progress < 40 && added != 28) {
            return Err("field area inconsistent with P7".into());
        }
        let colors = rows.iter().flat_map(|&row| (0..10).map(move |x|
            if row & (1<<x) == 0 { Ctk3Color::Empty } else { Ctk3Color::Gray })).collect();
        let doc = Ctk3Document::new(10, vec![Ctk3Page::new(rows.len(), colors)]);
        let code = encode_ctk3(&doc)?;
        if decode_ctk3_exact(&code)? != doc { return Err("CTK3 round trip failed".into()); }
        self.nodes.push(Node { bag, generation: self.generation, parent, progress, hold: hold.into(), cells, code });
        Ok(())
    }
}

fn main() -> Result<()> {
    let [_, input, out] = env::args_os().collect::<Vec<_>>().try_into()
        .map_err(|_| "usage: field-tree CANDIDATES.log NEW_DIRECTORY")?;
    let mut tree = Tree::default();
    for (i,line) in BufReader::new(fs::File::open(input)?).lines().enumerate() {
        tree.append(&line?).map_err(|e|format!("line {}: {e}", i+1))?;
    }
    if tree.nodes.is_empty() { return Err("no surviving candidates".into()); }
    fs::create_dir(&out)?;
    let mut files = BTreeMap::new();
    for (i,n) in tree.nodes.iter().enumerate() {
        let f = match files.entry(n.bag) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let path = std::path::Path::new(&out).join(format!("bag-{:02}.tsv", n.bag));
                let mut f = BufWriter::new(fs::File::create_new(path)?);
                writeln!(f,"node\tgeneration\tparent\tparent_generation\tlines\tprogress\tin_hold\tout_hold\tctk3")?;
                e.insert(f)
            }
        };
        let prev = n.parent.checked_sub(1).map(|j| &tree.nodes[j]);
        writeln!(f, "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", i+1, n.generation, n.parent,
            prev.map_or(0, |p|p.generation), n.progress-prev.map_or(0, |p|p.progress), n.progress,
            prev.map_or("Empty", |p|p.hold.as_str()), n.hold, n.code)?;
    }
    for f in files.values_mut() { f.flush()?; }
    println!("bags={} nodes={} generation={}", files.len(), tree.nodes.len(), tree.generation);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "candidate bag=1 generation=0 lines=1 parent=0 node=1 progress=1 entry=Held rows=[991, 1022]";
    const B: &str = "candidate bag=2 generation=0 lines=2 parent=1 node=2 progress=3 entry=Held rows=[991, 765, 700, 152]";

    #[test]
    fn rollback_reuses_ids_and_keeps_the_original_parent() {
        let mut t = Tree::default();
        t.append(A).unwrap();
        t.append(B).unwrap();
        assert_eq!(t.nodes[1].code, "ctk3_w0kCQBjwfb-8YgLsFA");
        t.append("rollback generation=0 discard_from=2").unwrap();
        assert!(t.append(B).is_err());
        t.append(&B.replace("generation=0","generation=1").replace("765, 700, 152","893, 828, 536")).unwrap();
        assert_eq!(t.nodes[1].code, "ctk3_w0kCQBjwfd88Ywgc5w");
        assert_eq!(t.nodes[t.nodes[1].parent-1].generation, 0);
        assert_eq!(t.nodes[1].generation, 1);
    }

    #[test]
    fn rejects_missing_parents_roots_and_malformed_rows() {
        let mut t = Tree::default();
        assert!(t.append(B).is_err());
        for bad in [A.replace("991", "1023"), A.replace("991","31"),
            A.replace("parent=0","parent=1"), A.replace("progress=1","progress=2"),
            A.replace("Held","Other"), A.trim_end_matches(']').to_owned()] {
            assert!(t.append(&bad).is_err());
        }
    }
}
