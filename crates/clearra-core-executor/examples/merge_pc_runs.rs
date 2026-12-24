//! Merge one supervised OP7P7 archive. Accepts the producer's run ID as the
//! sole argument and its completed fixed_field_cost_bench JSON on stdin.
//! Set up stdin inside the supervised command, since the manager closes it.
//! Only the final manifest commits an export. Never reuse a partial export.
#![recursion_limit = "256"]

use clearra_core_domain::{
    piece::piece_kind::PieceKind,
    solution::{
        NormalizedTilingSolutionKey, NormalizedTilingSolutionSetHasher, PiecePlacementMask,
        NORMALIZED_TILING_SOLUTION_KEY_ALGORITHM, NORMALIZED_TILING_SOLUTION_SET_HASH_ALGORITHM,
    },
};
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::{binary_heap::PeekMut, BinaryHeap},
    env,
    error::Error,
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Instant,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Row = [u16; 15];
const INVENTORY: &[u8; 15] = b"IIOOOTTSSZZJJLL";
const FULL: u64 = (1 << 60) - 1;
const PART_SIZE: u64 = 2_000_000;
// Leave room under the 256-descendant benchmark profile for the encoder.
const MAX_RUNS: usize = 240;
const HEADER: &[u8] = b"ctk1|initial=0000000000000000|placements=";
const LINE_BYTES: usize = HEADER.len() + 19 * INVENTORY.len();

fn main() -> Result<()> {
    if env::var("CLEARRA_RUNTIME_SUPERVISED").as_deref() != Ok("1")
        || env::var("CLEARRA_RUNTIME_PROFILE").as_deref() != Ok("benchmark-search")
    {
        return Err("merge_pc_runs requires the benchmark-search supervisor".into());
    }
    let started = Instant::now();
    let args: Vec<_> = env::args().skip(1).collect();
    let [run] = args.as_slice() else {
        return Err("usage: merge_pc_runs RUN_ID < completed-benchmark.json".into());
    };
    if run.is_empty()
        || run.len() > 200
        || !run
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
    {
        return Err("invalid producer run ID".into());
    }
    let mut report = Vec::new();
    io::stdin().take(1_048_577).read_to_end(&mut report)?;
    if report.len() > 1_048_576 {
        return Err("diagnostic JSON exceeds 1 MiB".into());
    }
    let evidence: Value = serde_json::from_slice(&report)?;
    let expected = validate_evidence(run, &evidence)?;
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let directory = base.join("build/research").join(format!("op7p7-{run}"));
    if directory.canonicalize()? != directory {
        return Err("archive directory cannot follow a symbolic link".into());
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            return Err("expected only original archive files, no export or symlinks".into());
        }
        if entry.file_name() != "catalog.bin" {
            paths.push(entry.path());
            if paths.len() > MAX_RUNS {
                return Err("exceeded supervised decompressor fan-in".into());
            }
        }
    }
    paths.sort_unstable();
    if expected > paths.len() as u64 * 1_000_000
        || paths
            .iter()
            .enumerate()
            .any(|(i, p)| *p != directory.join(format!("run-{i:06}.zst")))
    {
        return Err("archive run sequence or capacity is inconsistent".into());
    }
    let catalog_path = directory.join("catalog.bin");
    if fs::metadata(&catalog_path)?.len() > u64::from(u16::MAX) * 9 {
        return Err("invalid catalog size".into());
    }
    let table = fs::read(catalog_path)?;
    let catalog = decode_catalog(&table)?;
    let fields = &evidence["completed_backend_fields"];
    if fields["geometry_skeleton_count"] != catalog.len().to_string() {
        return Err("geometry skeleton count disagrees with catalog".into());
    }
    let export = directory.join("export");
    fs::create_dir(&export)?;
    let (unique, hash, parts) = merge(&paths, &catalog, &export, expected)?;
    let manifest = json!({
        "schema": "clearra.op7p7.ctk1-archive.v1",
        "complete": true,
        "case": "OP7P7", "rule": archive_rule(&evidence)?,
        "width": 10, "height": 6, "initial_board": "empty",
        "goal": "clear-to-empty", "exact_pieces": 15, "hold": true, "initial_hold": null,
        "first_draw": "O", "independent_full_bags": 2,
        "queue_count": evidence["compiled_materialized_pattern_count"],
        "covered_queue_count": fields["covered_pattern_count"].as_str().ok_or("missing coverage")?.parse::<u64>()?,
        "count": unique, "normalized_unique_solution_count": unique,
        "buildable_before_dedup": expected, "duplicates_removed": expected - unique,
        "normalized_solution_set_hash": hash,
        "normalized_solution_set_hash_algorithm": NORMALIZED_TILING_SOLUTION_SET_HASH_ALGORITHM,
        "normalized_solution_key_algorithm": NORMALIZED_TILING_SOLUTION_KEY_ALGORITHM,
        "format": "Zstandard, one canonical CTK1 ASCII key per LF-terminated line, globally strictly ascending in part order",
        "cell_index": "10*y+x on the original board, y=0 bottom, x=0 left",
        "identity": "Individual four-cell masks in I O T S Z J L order, ascending within each kind. No queue paths, moves or per-solution probability.",
        "part_size_rows": PART_SIZE, "parts": parts,
        "source_run_id": run, "source_runs": paths.len(),
        "source_binary_sha256": evidence["binary_sha256"],
        "compiled_source_commit": evidence["compiled_source_commit"],
        "diagnostic_sha256": format!("{:x}", Sha256::digest(&report)),
        "catalog_sha256": format!("{:x}", Sha256::digest(&table)),
        "progress": evidence["stage_profile"]["parallel_progress"],
        "coverage_only_retired": 0,
        "workers": fields["workers_used"],
        "backend_timing_ms": evidence["timing_ms"],
        "merge_and_export_ms": started.elapsed().as_millis(),
    });
    let temporary = export.join("manifest.partial");
    let mut file = File::create_new(&temporary)?;
    serde_json::to_writer_pretty(&mut file, &manifest)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, export.join("manifest.json"))?;
    println!("{unique} unique of {expected} buildable, {hash}");
    Ok(())
}

fn archive_rule(report: &Value) -> Result<&'static str> {
    match report["fixture"]["rule"].as_str() {
        Some("jstris180") => Ok("Jstris180"),
        Some("srs+") => Ok("SRS+"),
        _ => Err("unsupported OP7P7 rule".into()),
    }
}

fn validate_evidence(run: &str, report: &Value) -> Result<u64> {
    let f = &report["fixture"];
    let fields = &report["completed_backend_fields"];
    if report["schema"] != "clearra.fixed-field-cost-diagnostic.v1"
        || report["supervisor_run_id"] != run
        || report["case"] != "op7p7"
        || report["search_status"] != "completed"
        || report["backend_status"] != "completed"
        || report["cancellation_requested"] != false
        || !report["execution_error"].is_null()
        || report["archive_all_buildable_runs"] != true
        || report["compiled_materialized_pattern_count"] != 25_401_600
        || archive_rule(report).is_err()
        || f["queue"] != "OP7P7"
        || f["hold"] != true
        || !f["initial_hold"].is_null()
        || f["exact_pieces"] != 15
        || f["width"] != 10
        || f["height"] != 6
        || f["initial_cell_count"] != 0
        || f["count_policy"] != "unique"
        || fields["resource_truncated"] != "false"
        || fields["objective_search_complete"] != "true"
        || fields["buildability_verified"] != "true"
        || fields["coverage_pattern_count"] != "25401600"
        || fields["covered_pattern_count"] != "25401600"
    {
        return Err("completed OP7P7 search with full queue coverage required".into());
    }
    let profile = &report["stage_profile"];
    let p = &profile["parallel_progress"];
    let count = |key: &str| {
        p[key]
            .as_u64()
            .ok_or_else(|| format!("missing count {key}"))
    };
    let raw = count("family_raw")?;
    let emitted = count("emitted")?;
    let buildable = count("buildable_before_dedup")?;
    // shared_coverage_retire only stops recording redundant queue evidence.
    // coverage_only_retire actually skips candidates and invalidates this export.
    if profile["stages"]
        .as_array()
        .ok_or("missing stages")?
        .iter()
        .any(|s| s["stage"] == "wasm.parallel.coverage_only_retire")
        || raw != 17_908_756_157_184
        || count("visited_raw")? != raw
        || fields["geometry_candidate_family_count"] != raw.to_string()
        || emitted > raw
        || emitted != count("verified")?
        || buildable == 0
        || buildable > emitted
    {
        return Err("partial, retired or inconsistent traversal".into());
    }
    Ok(buildable)
}

struct Entry {
    placement: PiecePlacementMask,
    token: [u8; 18],
}

fn decode_catalog(table: &[u8]) -> Result<Vec<Entry>> {
    if table.is_empty() || !table.len().is_multiple_of(9) {
        return Err("incomplete catalog record".into());
    }
    let registry = standard_tetromino_registry();
    let mut previous = None;
    let mut catalog = Vec::with_capacity(table.len() / 9);
    for bytes in table.chunks_exact(9) {
        let piece = PieceKind::from_ascii(char::from(bytes[0])).map_err(|_| "invalid piece")?;
        let cells = u64::from_le_bytes(bytes[1..].try_into()?);
        if piece.as_ascii() as u8 != bytes[0]
            || cells.count_ones() != 4
            || cells & !FULL != 0
            || previous.is_some_and(|p| p >= (piece, cells))
        {
            return Err("invalid catalog placement or order".into());
        }
        previous = Some((piece, cells));
        // Gaps in the original vertical coordinates represent cleared rows.
        let mut packed = 0u64;
        let mut height = 0;
        let mut left = 10;
        for y in 0..6 {
            let bits = (cells >> (10 * y)) & 1023;
            if bits != 0 {
                packed |= bits << (10 * height);
                height += 1;
                left = left.min(bits.trailing_zeros());
            }
        }
        if !registry
            .get(piece)
            .ok_or("unknown piece")?
            .rotations()
            .iter()
            .any(|shape| {
                shape
                    .cells()
                    .iter()
                    .fold(0u64, |m, c| m | (1 << (10 * c.y() + c.x())))
                    == packed >> left
            })
        {
            return Err("catalog placement does not match its tetromino".into());
        }
        let placement = PiecePlacementMask::new(piece, cells);
        let key = NormalizedTilingSolutionKey::from_placements(0, [placement])
            .map_err(|_| "invalid placement")?;
        let token = key
            .as_str()
            .as_bytes()
            .strip_prefix(HEADER)
            .ok_or("unexpected CTK format")?
            .try_into()?;
        catalog.push(Entry { placement, token });
    }
    Ok(catalog)
}

// Reap failed pipelines as well as successful ones, including early errors
// while opening later runs. All children remain in the manager's process tree.
struct Zstd(Child);

impl Zstd {
    fn check(&mut self) -> Result<()> {
        let status = self.0.wait()?;
        if !status.success() {
            return Err(format!("zstd failed with {status}").into());
        }
        Ok(())
    }
}

impl Drop for Zstd {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

struct Run {
    decoder: Zstd,
    input: BufReader<ChildStdout>,
    last: Option<Row>,
    count: usize,
}

impl Run {
    fn open(path: &Path) -> Result<Self> {
        let mut decoder = Zstd(
            Command::new("zstd")
                .args(["-qdc", "--single-thread", "-M8MB"])
                .stdin(File::open(path)?)
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let pipe = decoder.0.stdout.take().ok_or("missing zstd output")?;
        Ok(Self {
            decoder,
            input: BufReader::with_capacity(64 * 1024, pipe),
            last: None,
            count: 0,
        })
    }

    fn next(&mut self) -> Result<Option<Row>> {
        if self.input.fill_buf()?.is_empty() {
            self.decoder.check()?;
            if self.count == 0 {
                return Err("empty worker run".into());
            }
            return Ok(None);
        }
        let mut bytes = [0u8; 30];
        self.input.read_exact(&mut bytes)?;
        let row: Row =
            std::array::from_fn(|i| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]));
        if self.count == 1_000_000 || self.last.is_some_and(|last| last > row) {
            return Err("oversized or unsorted worker run".into());
        }
        self.last = Some(row);
        self.count += 1;
        Ok(Some(row))
    }
}

struct Part {
    encoder: Zstd,
    output: BufWriter<ChildStdin>,
    path: PathBuf,
    offset: u64,
    count: u64,
}

impl Part {
    fn open(export: &Path, number: usize) -> Result<Self> {
        let path = export.join(format!("OP7P7-{number:04}.ctk1.zst"));
        let mut encoder = Zstd(
            Command::new("zstd")
                .args(["-q", "-5", "-T5", "-c"])
                .stdin(Stdio::piped())
                .stdout(File::create_new(&path)?)
                .spawn()?,
        );
        let pipe = encoder.0.stdin.take().ok_or("missing zstd input")?;
        Ok(Self {
            encoder,
            output: BufWriter::with_capacity(256 * 1024, pipe),
            path,
            offset: (number as u64 - 1) * PART_SIZE,
            count: 0,
        })
    }

    fn finish(mut self) -> Result<Value> {
        self.output.flush()?;
        drop(self.output);
        self.encoder.check()?;
        let mut file = File::open(&self.path)?;
        let mut digest = Sha256::new();
        let bytes = io::copy(&mut file, &mut digest)?;
        if bytes == 0 {
            return Err("empty compressed part".into());
        }
        let name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid part name")?;
        Ok(json!({
            "file": name, "offset": self.offset, "rows": self.count, "bytes": bytes,
            "uncompressed_bytes": self.count * LINE_BYTES as u64,
            "sha256": format!("{:x}", digest.finalize()),
        }))
    }
}

fn encode(
    row: Row,
    catalog: &[Entry],
    hasher: &mut NormalizedTilingSolutionSetHasher,
    line: &mut [u8; LINE_BYTES],
) -> Result<()> {
    let mut occupied = 0;
    hasher.begin_canonical_identity(0);
    for (i, id) in row.iter().copied().enumerate() {
        let entry = catalog.get(usize::from(id)).ok_or("row outside catalog")?;
        let placement = entry.placement;
        if (i > 0 && id <= row[i - 1])
            || placement.piece().as_ascii() as u8 != INVENTORY[i]
            || occupied & placement.cells_mask() != 0
        {
            return Err("invalid OP7P7 solution partition, inventory or order".into());
        }
        occupied |= placement.cells_mask();
        let offset = HEADER.len() + i * 19;
        line[offset..offset + 18].copy_from_slice(&entry.token);
        hasher.update_canonical_placement(placement, i == 0);
    }
    if occupied != FULL {
        return Err("incomplete six-line partition".into());
    }
    hasher.end_canonical_identity();
    Ok(())
}

fn merge(
    paths: &[PathBuf],
    catalog: &[Entry],
    export: &Path,
    expected: u64,
) -> Result<(u64, String, Vec<Value>)> {
    let mut runs = Vec::new();
    let mut heap = BinaryHeap::new();
    for (index, path) in paths.iter().enumerate() {
        let mut run = Run::open(path)?;
        let first = run.next()?.ok_or("empty run")?;
        heap.push(Reverse((first, index)));
        runs.push(run);
    }

    // Every row has the same sequence of piece kinds, so numeric catalog
    // order is also CTK1 lexical order. Compare the exact rows, never hashes.
    let mut previous = None;
    let mut hasher = NormalizedTilingSolutionSetHasher::default();
    let mut parts = Vec::new();
    let mut current: Option<Part> = None;
    let mut merged = 0;
    let mut unique = 0;
    let mut line = [b','; LINE_BYTES];
    line[..HEADER.len()].copy_from_slice(HEADER);
    line[LINE_BYTES - 1] = b'\n';
    while let Some(mut head) = heap.peek_mut() {
        let Reverse((row, index)) = *head;
        merged += 1;
        if merged > expected {
            return Err("more archive rows than verified successes".into());
        }
        if previous != Some(row) {
            encode(row, catalog, &mut hasher, &mut line)?;
            if current.is_none() {
                current = Some(Part::open(export, parts.len() + 1)?);
            }
            let part = current.as_mut().ok_or("missing output part")?;
            part.output.write_all(&line)?;
            part.count += 1;
            if part.count == PART_SIZE {
                parts.push(current.take().ok_or("missing full part")?.finish()?);
            }
            unique += 1;
            previous = Some(row);
        }
        if let Some(next) = runs[index].next()? {
            *head = Reverse((next, index));
        } else {
            PeekMut::pop(head);
        }
    }
    if merged != expected {
        return Err(format!("expected {expected} verified successes, merged {merged}").into());
    }
    if let Some(part) = current {
        parts.push(part.finish()?);
    }
    Ok((unique, hasher.finish(), parts))
}

#[cfg(test)]
mod tests {
    use super::{archive_rule, decode_catalog, validate_evidence};
    use serde_json::{json, Value};

    fn completed() -> Value {
        let raw = 17_908_756_157_184u64;
        json!({
            "schema": "clearra.fixed-field-cost-diagnostic.v1",
            "supervisor_run_id": "test", "case": "op7p7",
            "search_status": "completed", "backend_status": "completed",
            "cancellation_requested": false, "execution_error": null,
            "archive_all_buildable_runs": true, "compiled_materialized_pattern_count": 25_401_600,
            "fixture": {
                "rule": "jstris180", "queue": "OP7P7", "hold": true, "initial_hold": null,
                "exact_pieces": 15, "width": 10, "height": 6, "initial_cell_count": 0,
                "count_policy": "unique"
            },
            "completed_backend_fields": {
                "resource_truncated": "false", "objective_search_complete": "true",
                "buildability_verified": "true", "geometry_candidate_family_count": raw.to_string(),
                "coverage_pattern_count": "25401600", "covered_pattern_count": "25401600"
            },
            "stage_profile": {
                "stages": [{"stage": "wasm.parallel.shared_coverage_retire"}],
                "parallel_progress": {
                    "family_raw": raw, "visited_raw": raw, "emitted": 37,
                    "verified": 37, "buildable_before_dedup": 12
                }
            }
        })
    }

    #[test]
    fn only_queue_accounting_may_retire_early() {
        let mut report = completed();
        assert_eq!(validate_evidence("test", &report).unwrap(), 12);
        report["stage_profile"]["stages"][0]["stage"] = json!("wasm.parallel.coverage_only_retire");
        assert!(validate_evidence("test", &report).is_err());
    }

    #[test]
    fn full_queue_coverage_does_not_certify_a_partial_archive() {
        let report = completed();
        assert!(validate_evidence("another-run", &report).is_err());
        let mut plus = report.clone();
        plus["fixture"]["rule"] = json!("srs+");
        assert_eq!(archive_rule(&plus).unwrap(), "SRS+");
        assert_eq!(validate_evidence("test", &plus).unwrap(), 12);
        plus["fixture"]["rule"] = json!("unknown");
        assert!(validate_evidence("test", &plus).is_err());
        for (field, value) in [
            ("/cancellation_requested", json!(true)),
            (
                "/completed_backend_fields/resource_truncated",
                json!("true"),
            ),
            (
                "/stage_profile/parallel_progress/visited_raw",
                json!(17_908_756_157_183u64),
            ),
            ("/stage_profile/parallel_progress/verified", json!(36)),
            (
                "/stage_profile/parallel_progress/buildable_before_dedup",
                Value::Null,
            ),
        ] {
            let mut partial = report.clone();
            *partial.pointer_mut(field).unwrap() = value;
            assert!(validate_evidence("test", &partial).is_err(), "{field}");
        }
    }

    #[test]
    fn projected_o_keeps_original_rows_but_invalid_catalog_entries_fail() {
        let cells = 3u64 | (3 << 20);
        let mut record = [b'O'; 9];
        record[1..].copy_from_slice(&cells.to_le_bytes());
        let entries = decode_catalog(&record).unwrap();
        assert_eq!(entries[0].placement.cells_mask(), cells);
        assert_eq!(&entries[0].token, b"O:0000000000300003");
        assert!(decode_catalog(&record[..8]).is_err());
        assert!(decode_catalog(&[record, record].concat()).is_err());
        record[0] = b'I';
        assert!(decode_catalog(&record).is_err());
        record[1..].copy_from_slice(&(15u64 << 58).to_le_bytes());
        assert!(decode_catalog(&record).is_err());
    }
}
