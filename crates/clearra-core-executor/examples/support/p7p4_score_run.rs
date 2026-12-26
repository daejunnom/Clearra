mod finish;
mod p7p4;

use clearra_core_domain::execution_cancellation::ExecutionControl;
use clearra_core_executor::bag_split::{Board, Split, ROWS, SECOND};
use clearra_core_executor::WasmCpuSearchBackend;
use clearra_objectives::policy::score_objective_policy::ScoreObjectivePolicy;
use clearra_postprocess::score_profile_with_memory_guard;
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed},
        Mutex,
    },
    time::Instant,
};

#[derive(Default)]
struct Field {
    count: AtomicU32,
    sum: AtomicU64,
    doubles: AtomicU32,
}
struct State {
    board: Board,
    log: Vec<u8>,
    worker: usize,
}

pub fn execute() -> Result<(), &'static str> {
    let now = Instant::now();
    let mut args = std::env::args_os().skip(1);
    let ids =
        p7p4::read(args.next().ok_or("missing inventory")?).map_err(|_| "invalid inventory")?;
    let path = PathBuf::from(args.next().ok_or("missing directory")?);
    let option = args.next();
    if option.as_deref() == Some(std::ffi::OsStr::new("finish")) {
        assert!(args.next().is_none());
        return finish::export(&path, &ids);
    }
    let n = option.map_or(ids.len(), |n| n.to_str().unwrap().parse().unwrap());
    assert!(n > 0 && n <= ids.len() && args.next().is_none());
    fs::create_dir(&path).map_err(|_| "need a fresh output directory")?;
    let workers = std::thread::available_parallelism().unwrap().get();
    let control = ExecutionControl::default().with_parallelism(workers);
    let problem = p7p4::compile(workers, true);
    let split = Split::new(&problem);
    let (profile, _) =
        score_profile_with_memory_guard(ScoreObjectivePolicy::summary(), 0, u128::MAX).unwrap();
    let best: Vec<AtomicU16> = (0..ROWS * SECOND).map(|_| AtomicU16::new(0)).collect();
    let fields: Vec<Field> = (0..n).map(|_| Field::default()).collect();
    let logs: Vec<_> = (0..workers)
        .map(|i| {
            Mutex::new(BufWriter::with_capacity(
                256 * 1024,
                File::create_new(path.join(format!("worker-{i}"))).unwrap(),
            ))
        })
        .collect();
    let done = AtomicUsize::new(0);
    let events = AtomicU64::new(0);
    eprintln!(
        "inventory={} selected={n} workers={workers} initialized={:?}",
        p7p4::CTS,
        now.elapsed()
    );
    // Shared: split tables, full inventory backing, atomic maxima, field
    // totals. Private: row values, tail scratch, activity and buffered log.
    let peak = WasmCpuSearchBackend::visit_scoring_graphs(
        &problem,
        &ids[..n],
        &control,
        128 << 20,
        4 << 20,
        4u128 << 30,
        |worker| {
            Ok(State {
                worker,
                board: Board::new(),
                log: Vec::with_capacity(8 + ROWS * 24 * 8),
            })
        },
        |w, i, graph| {
            let b = &mut w.board;
            b.solve(&split, graph, &profile, &control)?;
            let col = &split.columns[b.doubles];
            let mut sum = 0u64;
            let mut count = 0u32;
            let log = &mut w.log;
            log.clear();
            log.extend_from_slice(&(i as u32).to_le_bytes());
            log.extend_from_slice(&0u32.to_le_bytes());
            for &a in &b.touched {
                let row = &b.scores[a];
                let mut bits = b.active[a];
                let base = a * SECOND;
                let mut eligible = 0u32;
                count += bits.count_ones();
                while bits != 0 {
                    let j = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let score = row[j].score;
                    sum += u64::from(score - 1);
                    for &r in &col.ranks[j][..col.copies] {
                        let cell = &best[base + usize::from(r)];
                        let old = cell.load(Relaxed);
                        if score < old {
                            continue;
                        }
                        if score == old || cell.fetch_max(score, Relaxed) <= score {
                            eligible |= 1 << j;
                        }
                    }
                }
                // Each queue only moves up. A candidate omitted here can
                // never be a final winner. Recheck each represented queue
                // against the joined maxima, including every tied field.
                while eligible != 0 {
                    let j = eligible.trailing_zeros() as usize;
                    let value = row[j];
                    let mut mask = 1u32 << j;
                    eligible ^= mask;
                    let mut rest = eligible;
                    while rest != 0 {
                        let k = rest.trailing_zeros() as usize;
                        rest &= rest - 1;
                        if row[k].score == value.score && row[k].attack == value.attack {
                            mask |= 1 << k;
                        }
                    }
                    eligible &= !mask;
                    log.extend_from_slice(&(a as u16).to_le_bytes());
                    log.extend_from_slice(&mask.to_le_bytes()[..3]);
                    log.extend_from_slice(&value.score.to_le_bytes());
                    log.push(u8::try_from(value.attack).map_err(|_| "attack overflow")?);
                }
            }
            let weight = 2 * col.copies as u32;
            fields[i].count.store(count * weight, Relaxed);
            fields[i].sum.store(sum * u64::from(weight), Relaxed);
            fields[i].doubles.store(b.doubles as u32, Relaxed);
            let len = log.len() as u32 / 8 - 1;
            log[4..8].copy_from_slice(&len.to_le_bytes());
            let rows = events.fetch_add(u64::from(len), Relaxed) + u64::from(len);
            if rows > 600_000_000 {
                return Err("provisional spill limit exceeded");
            }
            logs[w.worker]
                .lock()
                .unwrap()
                .write_all(log)
                .map_err(|_| "log write")?;
            let k = done.fetch_add(1, Relaxed) + 1;
            if k % 10000 == 0 || k == n {
                eprintln!("fields={k}/{n} elapsed={:?} rows={rows}", now.elapsed());
            }
            Ok(())
        },
    )?;
    assert_eq!(done.load(Relaxed), n);
    for log in logs {
        log.into_inner().unwrap().flush().map_err(|_| "log flush")?;
    }
    let mut fb = BufWriter::new(File::create_new(path.join("fields")).unwrap());
    let mut cells = 0u64;
    for field in fields {
        let c = field.count.into_inner();
        assert!(c > 0);
        cells += u64::from(c);
        fb.write_all(&c.to_le_bytes()).unwrap();
        fb.write_all(&field.sum.into_inner().to_le_bytes()).unwrap();
        fb.write_all(&field.doubles.into_inner().to_le_bytes())
            .unwrap();
    }
    fb.flush().unwrap();
    let mut total = 0u64;
    let mut covered = 0;
    let mut highest = 0;
    let mut bb = BufWriter::new(File::create_new(path.join("maxima")).unwrap());
    for cell in best {
        let score = cell.into_inner();
        if score != 0 {
            covered += 2;
            total += u64::from(score - 1) * 2;
            highest = highest.max(score - 1)
        }
        bb.write_all(&score.to_le_bytes()).unwrap();
    }
    bb.flush().unwrap();
    fs::write(path.join("joined"), format!("{workers} {n}\n")).unwrap();
    println!("fields={n} cells={cells} covered={covered} highest={highest} total={total} average={:.12} admitted={peak} elapsed={:?}",total as f64/(ROWS*2*SECOND) as f64,now.elapsed());
    if n == ids.len() {
        drop(split);
        drop(problem);
        finish::export(&path, &ids)?;
    }
    Ok(())
}
