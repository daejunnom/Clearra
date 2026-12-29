//! A bounded, opt-in reverse pass for layers that fit in RAM together.
//! The strip order and published windows stay unchanged. A checkpoint
//! records an input prefix, never a completed output range.
use super::*;
use std::io::{BufReader, BufWriter, Read, Write};
use std::process::{Command, Stdio};

const BUFFER: usize = 128 * 1024;
const LIMIT: usize = 5 << 30;

// No tasks can still be writing the bitmap at a checkpoint boundary.
// The exact input indexes and the ordinal layout are bound to the cursor.
fn save(path: &Path, identity: &[u8; 32], done: usize, w: &Window) {
    let tmp = path.with_extension("zst.part");
    let file = fs::File::create(&tmp).unwrap();
    let mut z = Command::new("zstd")
        .args(["-q", "-1", "-T1", "-c"])
        .stdin(Stdio::piped())
        .stdout(file.try_clone().unwrap())
        .spawn()
        .unwrap();
    let mut out = BufWriter::with_capacity(BUFFER, z.stdin.take().unwrap());
    let mut digest = Sha256::new();
    let mut write = |v: &[u8]| {
        digest.update(v);
        out.write_all(v).unwrap();
    };
    write(identity);
    write(&(done as u64).to_le_bytes());
    let mut buf = vec![0; BUFFER];
    for src in w.bits.chunks(BUFFER / 8) {
        for (v, b) in src.iter().zip(buf.chunks_exact_mut(8)) {
            b.copy_from_slice(&v.load(Ordering::Relaxed).to_le_bytes());
        }
        write(&buf[..src.len() * 8]);
    }
    out.write_all(&digest.finalize()).unwrap();
    out.flush().unwrap();
    drop(out);
    assert!(z.wait().unwrap().success());
    file.sync_all().unwrap();
    drop(file);
    fs::rename(tmp, path).unwrap();
}
fn restore(path: &Path, identity: &[u8; 32], w: &Window) -> usize {
    let mut z = Command::new("zstd")
        .args(["-q", "-d", "-c"])
        .stdin(fs::File::open(path).unwrap())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut src = BufReader::with_capacity(BUFFER, z.stdout.take().unwrap());
    let mut digest = Sha256::new();
    let mut read = |v: &mut [u8]| {
        src.read_exact(v).unwrap();
        digest.update(v);
    };
    let mut signature = [0; 32];
    let mut pos = [0; 8];
    read(&mut signature);
    read(&mut pos);
    let mut buf = vec![0; BUFFER];
    for dest in w.bits.chunks(BUFFER / 8) {
        read(&mut buf[..dest.len() * 8]);
        for (v, b) in dest.iter().zip(buf.chunks_exact(8)) {
            v.store(u64::from_le_bytes(b.try_into().unwrap()), Ordering::Relaxed);
        }
    }
    let mut proof = [0; 32];
    src.read_exact(&mut proof).unwrap();
    assert_eq!(src.read(&mut buf).unwrap(), 0);
    drop(src);
    assert!(z.wait().unwrap().success());
    assert_eq!(
        signature, *identity,
        "changed reverse inputs or rank layout"
    );
    assert_eq!(
        proof,
        <[u8; 32]>::from(digest.finalize()),
        "reverse cursor checksum"
    );
    u64::from_le_bytes(pos) as usize
}

impl Job {
    pub(super) fn fused_back(&self, id: Cell) -> bool {
        if !self.plan.has(Plan::SMART)
            || id.k * 4 == id.c * 10
            || id.k * 4 == 10 * self.g.height as usize
        {
            return false;
        }
        let Ok(value) = std::env::var("CLEARRA_HYDRA_FUSED_BYTES") else {
            return false;
        };
        let limit = value.parse::<usize>().unwrap().min(LIMIT);
        let rank = self.space(id);
        let n = rank.len();
        if n <= self.window || n.div_ceil(64) > limit / 8 {
            return false;
        }
        let root = self.root(id);
        let input = root.join("prefix.zst");
        // Fall back to the original window loop for an ordinary partial
        // layer. Do not replay already published ranges as an optimization.
        let continuing = input.try_exists().unwrap();
        if !continuing
            && self
                .range(id)
                .any(|(a, b)| root.join(format!("{a}-{b}.ok")).exists())
        {
            return false;
        }
        fs::create_dir_all(&root).unwrap();
        let start = Instant::now();
        let mut identity = Sha256::new();
        identity.update(format!(
            "jstris-i2-cut-prefix-v1/{}/{}/{}/{}/{n}\n",
            self.g.height,
            self.plan.0,
            self.window,
            id.key()
        ));
        let next = id.k + 1;
        let inputs: Vec<_> = (id.c..=(id.c + 4).min(4 * next / 10))
            .map(|c| {
                let child = self.source(next, c);
                let mut route = Route::new(&self.g, self.space(id), id.c, c);
                route.sets = id.c == c;
                let rows = self.index(child);
                identity.update(Sha256::digest(rows.as_bytes()));
                (child, route, rows)
            })
            .collect();
        let identity: [u8; 32] = identity.finalize().into();
        let mut tasks = Vec::new();
        for (child, route, rows) in &inputs {
            tasks.extend(rows.lines().skip(1).map(|line| (*child, route, line)));
        }
        let w = Window::allocate(0, n);
        let mut done = if continuing {
            restore(&input, &identity, &w)
        } else {
            0
        };
        assert!(done <= tasks.len());
        eprintln!("FUSED {} ranks={n} shards={done}/{}", id.key(), tasks.len());
        let mut saved = Instant::now();
        let mut progress = Instant::now();
        let take = |p: u64, _: u8, lock: Lock<'_>| self.reverse_mark(id.c, &rank, &w, p, lock);
        for batch in tasks[done..].chunks(16 * self.workers) {
            let cursor = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                for _ in 0..self.workers.min(batch.len()) {
                    scope.spawn(|| loop {
                        let Some(&(child, route, line)) =
                            batch.get(cursor.fetch_add(1, Ordering::Relaxed))
                        else {
                            break;
                        };
                        route.visit(&self.checked(child, line), &w, take);
                    });
                }
            });
            done += batch.len();
            if progress.elapsed().as_secs() >= 60 || done == tasks.len() {
                eprintln!(
                    "VISIT {} shards={done}/{} ms={}",
                    id.key(),
                    tasks.len(),
                    start.elapsed().as_millis()
                );
                progress = Instant::now();
            }
            if saved.elapsed().as_secs() >= 300
                || (done == tasks.len() && start.elapsed().as_secs() >= 300)
            {
                let timer = Instant::now();
                save(&input, &identity, done, &w);
                eprintln!(
                    "CURSOR {} shards={done}/{} bytes={} save_ms={}",
                    id.key(),
                    tasks.len(),
                    fs::metadata(&input).unwrap().len(),
                    timer.elapsed().as_millis()
                );
                saved = Instant::now();
            }
        }
        let search = start.elapsed();
        for (a, b) in self.range(id) {
            if !root.join(format!("{a}-{b}.ok")).exists() {
                self.store_slice(id, &w, a, b);
            }
        }
        drop(w);
        self.commit(id);
        if input.try_exists().unwrap() {
            fs::remove_file(input).unwrap();
        }
        eprintln!(
            "FUSED_END {} search_ms={} total_ms={}",
            id.key(),
            search.as_millis(),
            start.elapsed().as_millis()
        );
        true
    }
}

#[test]
#[ignore = "supervised local zstd checkpoint roundtrip"]
fn hydra_cursor_roundtrip() {
    let (_, base) = membership::config();
    let guard = disposable(&base);
    let path = guard.0.join("prefix.zst");
    let w = Window::allocate(0, BUFFER * 16 + 17);
    let d = [29; 32];
    w.mark(0);
    w.mark(BUFFER * 8 + 1);
    save(&path, &d, 100, &w);
    w.mark(w.end - 1);
    save(&path, &d, 300, &w);
    let target = Window::allocate(0, w.end);
    assert_eq!(restore(&path, &d, &target), 300);
    assert!(target
        .bits
        .iter()
        .zip(&w.bits)
        .all(|(x, y)| x.load(Ordering::Relaxed) == y.load(Ordering::Relaxed)));
    assert!(std::panic::catch_unwind(|| restore(&path, &[0; 32], &target)).is_err());
}
