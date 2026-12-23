//! Native diagnostic only. Stream bounded sorted catalog runs before
//! releasing a worker. The caller owns global deduplication and publication.
use super::{GeometryCandidate, GeometryCatalog, WasmExactSearchError};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

pub(in super::super) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("CLEARRA_AB_ARCHIVE_RUNS").as_deref() == Ok("1")
            && std::env::var("CLEARRA_RUNTIME_SUPERVISED").as_deref() == Ok("1")
            && std::env::var("CLEARRA_RUNTIME_PROFILE").as_deref() == Ok("benchmark-search")
    })
}

const CAP: usize = 1_000_000;
const ERROR: WasmExactSearchError =
    WasmExactSearchError::InvalidProblem("wasm_diagnostic_archive_run_failed");
pub(in super::super) struct Runs {
    directory: PathBuf,
    rows: Vec<[u16; 15]>,
}
impl Runs {
    pub fn bytes(&self) -> (usize, usize) {
        let size = core::mem::size_of::<[u16; 15]>();
        (self.rows.capacity() * size, self.rows.len() * size)
    }

    pub fn new(catalog: &GeometryCatalog) -> Result<Self, WasmExactSearchError> {
        if catalog.width() != 10
            || catalog.height() != 6
            || catalog.initial_board() != 0
            || catalog.skeleton_count() > u16::MAX as usize
        {
            return Err(ERROR);
        }
        let run = std::env::var("CLEARRA_RUNTIME_RUN_ID").map_err(|_| ERROR)?;
        if run.is_empty()
            || !run
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(ERROR);
        }
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/research")
            .join(format!("op7p7-{run}"));
        let mut table = Vec::new();
        let mut last = None;
        for index in 0..catalog.skeleton_count() {
            let row = catalog.skeleton(index as u32);
            let key = (super::super::piece_index(row.piece), row.cells);
            if last.is_some_and(|previous| previous >= key) {
                return Err(ERROR);
            }
            last = Some(key);
            table.push(row.piece.as_ascii() as u8);
            table.extend_from_slice(&row.cells.to_le_bytes());
        }
        match File::create_new(directory.join("catalog.bin")) {
            Ok(mut f) => f.write_all(&table).map_err(|_| ERROR)?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(_) => return Err(ERROR),
        }
        Ok(Self {
            directory,
            rows: Vec::new(),
        })
    }

    pub fn push(&mut self, candidate: &GeometryCandidate) -> Result<(), WasmExactSearchError> {
        let ids: &[u32; 15] = candidate.row_ids().try_into().map_err(|_| ERROR)?;
        if self.rows.is_empty() {
            self.rows.try_reserve_exact(CAP).map_err(|_| ERROR)?;
        }
        self.rows.push(ids.map(|id| id as u16));
        if self.rows.len() == CAP {
            self.flush()?;
        }
        Ok(())
    }
    pub fn flush(&mut self) -> Result<(), WasmExactSearchError> {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        if self.rows.is_empty() {
            return Ok(());
        }
        let index = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = self.directory.join(format!("run-{index:06}.zst"));
        self.rows.sort_unstable();
        let mut child = Command::new("zstd")
            .args(["-q", "-3", "--single-thread", "-c"])
            .stdin(Stdio::piped())
            .stdout(File::create_new(&path).map_err(|_| ERROR)?)
            .spawn()
            .map_err(|_| ERROR)?;
        let mut output = BufWriter::with_capacity(262144, child.stdin.take().expect("piped stdin"));
        let written = (|| -> io::Result<()> {
            for row in &self.rows {
                let mut bytes = [0u8; 30];
                for (pair, id) in bytes.chunks_exact_mut(2).zip(row) {
                    pair.copy_from_slice(&id.to_le_bytes());
                }
                output.write_all(&bytes)?;
            }
            output.flush()
        })();
        drop(output);
        let status = child.wait().map_err(|_| ERROR)?;
        if !status.success() || written.is_err() {
            return Err(ERROR);
        }
        self.rows.clear();
        Ok(())
    }
}
