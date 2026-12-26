//! Join partial maxima by the original rank. For tied fields the canonical
//! witness is the least field ID, with attack taken from its own first trace.
use super::{
    bag_split::{Split, ROWS, SECOND},
    p7p4,
};
use clearra_core_domain::{
    execution_cancellation::ExecutionControl,
    parallel_work::try_for_each_chunk,
    solution::normalized_tiling_solution::{
        NormalizedTilingSolutionKey as Key, StandardBoard64TilingIdentity as Identity,
    },
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::Path,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

struct Results<'a> {
    parts: usize,
    split: &'a Split,
    path: &'a Path,
    fields: &'a [u8],
    best: &'a [u16],
}

impl Results<'_> {
    fn scan(&self, control: &ExecutionControl, add: impl Fn(usize, u32) + Sync) {
        let seen: Vec<_> = (0..self.fields.len() / 16)
            .map(|_| AtomicU32::new(0))
            .collect();
        try_for_each_chunk(
            control,
            self.parts,
            1,
            || Ok::<_, ()>(()),
            |_, range| {
                for part in range {
                    let file = self.path.join(format!("worker-{part}"));
                    // The spill is bounded globally. Uneven scheduling
                    // must not impose a second, per-worker file limit.
                    let mut stream =
                        BufReader::with_capacity(256 * 1024, File::open(file).unwrap());
                    let mut head = [0; 8];
                    while !stream.fill_buf().unwrap().is_empty() {
                        stream.read_exact(&mut head).unwrap();
                        let field = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
                        let rows = u32::from_le_bytes(head[4..].try_into().unwrap());
                        assert_eq!(seen[field].fetch_add(1, Relaxed), 0);
                        let col = &self.split.columns[self.fields[16 * field + 12] as usize];
                        for _ in 0..rows {
                            let mut r = [0; 8];
                            stream.read_exact(&mut r).unwrap();
                            let a = u16::from_le_bytes([r[0], r[1]]) as usize;
                            let mut mask = u32::from_le_bytes([r[2], r[3], r[4], 0]);
                            let score = u16::from_le_bytes([r[5], r[6]]);
                            let tag = (((field + 1) as u32) << 8) | u32::from(r[7]);
                            assert!(a < ROWS && mask != 0 && score > 0);
                            while mask != 0 {
                                let j = mask.trailing_zeros() as usize;
                                mask &= mask - 1;
                                for &b in &col.ranks[j][..col.copies] {
                                    let slot = a * SECOND + b as usize;
                                    assert!(self.best[slot] >= score);
                                    if self.best[slot] == score {
                                        add(slot, tag)
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(seen.into_iter().all(|v| v.into_inner() == 1));
    }
}

fn output(path: &Path, name: &str) -> BufWriter<File> {
    BufWriter::with_capacity(256 * 1024, File::create_new(path.join(name)).unwrap())
}
pub(super) fn export(path: &Path, ids: &[Identity]) -> Result<(), &'static str> {
    let workers = std::thread::available_parallelism().unwrap().get();
    let control = ExecutionControl::default().with_parallelism(workers);
    let problem = p7p4::compile(workers, true);
    let u = problem.piece_source().materialized_universe().unwrap();
    let split = Split::new(&problem);
    let header =
        fs::read_to_string(path.join("joined")).map_err(|_| "missing completed score run")?;
    let params: Vec<usize> = header
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let [parts, n] = params[..] else {
        return Err("invalid score run manifest");
    };
    assert_eq!(n, ids.len());
    let fields = fs::read(path.join("fields")).unwrap();
    assert_eq!(fields.len(), 16 * n);
    let raw = fs::read(path.join("maxima")).unwrap();
    assert_eq!(raw.len(), ROWS * SECOND * 2);
    let best: Vec<_> = raw
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .collect();
    let r = Results {
        parts,
        split: &split,
        path,
        fields: &fields,
        best: &best,
    };
    let cursor: Vec<_> = (0..best.len()).map(|_| AtomicU32::new(0)).collect();
    r.scan(&control, |slot, _| {
        cursor[slot].fetch_add(1, Relaxed);
    });
    let mut offsets = Vec::with_capacity(best.len() + 1);
    offsets.push(0usize);
    for (cell, &s) in cursor.iter().zip(&best) {
        let count = cell.swap(0, Relaxed) as usize;
        assert_eq!(count == 0, s == 0);
        offsets.push(offsets.last().unwrap().checked_add(count).unwrap());
    }
    let total = *offsets.last().unwrap();
    if total > 256_000_000 {
        return Err("tie storage admission exceeded");
    }
    let winners: Vec<_> = (0..total).map(|_| AtomicU32::new(0)).collect();
    r.scan(&control, |slot, tag| {
        let i = offsets[slot] + cursor[slot].fetch_add(1, Relaxed) as usize;
        assert!(i < offsets[slot + 1]);
        winners[i].store(tag, Relaxed);
    });
    let mut inverse = vec![usize::MAX; 5040];
    for (a, pair) in split.first.iter().enumerate() {
        for &rank in pair {
            assert_eq!(inverse[rank], usize::MAX);
            inverse[rank] = a;
        }
    }
    let tags: Vec<_> = winners.into_iter().map(AtomicU32::into_inner).collect();
    let out = path.join("results");
    fs::create_dir(&out).map_err(|_| "results directory already exists")?;
    // Seven queue files keep each table below spreadsheet row limits.
    // All tables use one-based IDs except the native queue rank.
    let order = clearra_core_domain::piece::piece_kind::PieceKind::STANDARD_TETROMINOES;
    try_for_each_chunk(
        &control,
        15,
        1,
        || Ok::<_, ()>(Vec::new()),
        |scratch, jobs| {
            for job in jobs {
                if job == 14 {
                    let mut dst = output(&out, "fields.tsv");
                    writeln!(
                        dst,
                        "field_id\tsuccess_count\tscore_sum\tmean_score\tnormalized_field_key"
                    )
                    .unwrap();
                    for (i, (id, row)) in ids.iter().zip(fields.chunks_exact(16)).enumerate() {
                        let count = u32::from_le_bytes(row[..4].try_into().unwrap());
                        let sum = u64::from_le_bytes(row[4..12].try_into().unwrap());
                        let key = Key::from_standard_board64_identity(*id);
                        writeln!(
                            dst,
                            "{}\t{count}\t{sum}\t{:.12}\t{key}",
                            i + 1,
                            sum as f64 / 4_233_600.0
                        )
                        .unwrap();
                    }
                    dst.flush().unwrap();
                } else if job < 7 {
                    let mut dst = output(
                        &out,
                        &format!("queues-{}.tsv", order[job].as_ascii() as char),
                    );
                    writeln!(
                        dst,
                        "rank\tqueue\tscore\tattack\tfield_id\ttie_count\twinner_set_id"
                    )
                    .unwrap();
                    for rank in job * 720 * SECOND..(job + 1) * 720 * SECOND {
                        let slot = inverse[rank / SECOND] * SECOND + rank % SECOND;
                        let ties = &tags[offsets[slot]..offsets[slot + 1]];
                        let tag = ties.iter().copied().min().unwrap_or_default();
                        let seq = u.sequence_at(rank);
                        let mut q = [0; 11];
                        for (v, p) in q.iter_mut().zip(seq.iter()) {
                            *v = p.as_ascii() as u8;
                        }
                        write!(dst, "{rank}\t").unwrap();
                        dst.write_all(&q).unwrap();
                        writeln!(
                            dst,
                            "\t{}\t{}\t{}\t{}\t{}",
                            best[slot].saturating_sub(1),
                            tag & 255,
                            tag >> 8,
                            ties.len(),
                            slot + 1
                        )
                        .unwrap();
                    }
                    dst.flush().unwrap();
                } else {
                    let k = job - 7;
                    let mut dst = output(&out, &format!("winners-{}.tsv", k + 1));
                    writeln!(dst, "winner_set_id\tfield_ids\tattacks").unwrap();
                    for slot in k * 360 * SECOND..(k + 1) * 360 * SECOND {
                        let ties = &tags[offsets[slot]..offsets[slot + 1]];
                        assert_eq!(ties.len(), cursor[slot].load(Relaxed) as usize);
                        scratch.clear();
                        scratch.extend_from_slice(ties);
                        scratch.sort_unstable();
                        assert!(scratch.windows(2).all(|w| w[0] >> 8 < w[1] >> 8));
                        write!(dst, "{}\t", slot + 1).unwrap();
                        for (i, &tag) in scratch.iter().enumerate() {
                            assert!(tag >> 8 > 0);
                            if i > 0 {
                                write!(dst, ",").unwrap();
                            }
                            write!(dst, "{}", tag >> 8).unwrap();
                        }
                        write!(dst, "\t").unwrap();
                        for (i, &tag) in scratch.iter().enumerate() {
                            if i > 0 {
                                write!(dst, ",").unwrap();
                            }
                            write!(dst, "{}", tag & 255).unwrap();
                        }
                        writeln!(dst).unwrap();
                    }
                    dst.flush().unwrap();
                }
            }
            Ok(())
        },
    )
    .unwrap();
    let mut hist = BTreeMap::new();
    let mut sum = 0u64;
    let mut ties = 0;
    let mut max_ties = 0;
    let mut positions = 0;
    for (i, &v) in best.iter().enumerate() {
        let s = v.saturating_sub(1);
        *hist.entry(s).or_insert(0usize) += 2;
        sum += u64::from(s) * 2;
        let n = offsets[i + 1] - offsets[i];
        if n > 1 {
            ties += 2
        }
        max_ties = max_ties.max(n);
        if v > 0 {
            positions += 2
        }
    }
    let mut dst = output(&out, "distribution.tsv");
    writeln!(dst, "score\tqueue_count").unwrap();
    for (score, count) in &hist {
        writeln!(dst, "{score}\t{count}").unwrap();
    }
    dst.flush().unwrap();
    println!("boards={n} covered={positions} sum={sum} mean={:.12} min={:?} max={:?} winner_rows={} tied_queues={ties} max_ties={max_ties}",sum as f64/4_233_600.0,hist.first_key_value(),hist.last_key_value(),total*2);
    Ok(())
}
