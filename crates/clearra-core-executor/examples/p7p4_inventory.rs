//! Reproducible input for the bounded SRS+ scoring benchmark. Pass a new
//! file in the benchmark artifact directory. The complete set is checked
//! against the established native unique-solution fixture before reuse.
#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
#[path = "support/p7p4.rs"]
mod p7p4;

#[cfg(not(all(feature = "parallel", not(target_family = "wasm"))))]
fn main() {
    eprintln!("p7p4_inventory requires native --features parallel");
}

#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
fn main() -> std::io::Result<()> {
    use clearra_core_domain::execution_cancellation::ExecutionControl;
    use clearra_core_executor::WasmCpuSearchBackend;
    use std::{
        fs::File,
        io::{BufWriter, Write},
        path::PathBuf,
        time::Instant,
    };

    let output = PathBuf::from(std::env::args_os().nth(1).expect("output path"));
    let workers = std::thread::available_parallelism()?.get();
    let clock = Instant::now();
    let control = ExecutionControl::default().with_parallelism(workers);
    let problem = p7p4::compile(workers, false);
    let result = WasmCpuSearchBackend::execute_with_control(&problem, &control).expect("inventory");
    let n = result.normalized_identity_count();
    eprintln!(
        "workers={workers} elapsed={:?} identities={n} hash={:?}",
        clock.elapsed(),
        result.field("normalized_solution_set_hash")
    );
    assert_eq!(result.field("objective_search_complete"), Some("true"));
    assert_eq!(n, p7p4::COUNT);
    assert_eq!(
        result.field("normalized_solution_set_hash"),
        Some(p7p4::CTS)
    );
    let mut out = BufWriter::new(File::create_new(&output)?);
    for offset in (0..n).step_by(2048) {
        let mut block = Vec::with_capacity(2048 * 90);
        result
            .for_each_normalized_identity(offset, 2048.min(n - offset), |id| {
                assert_eq!(id.initial_board_mask(), 0);
                assert_eq!(id.placement_count(), 10);
                for i in 0..10 {
                    let p = id.placement(i).unwrap();
                    block.push(p.piece().as_ascii() as u8);
                    block.extend_from_slice(&p.cells_mask().to_le_bytes());
                }
            })
            .expect("canonical identity page");
        out.write_all(&block)?;
    }
    out.flush()?;
    drop(out);
    drop(result);
    let verified = p7p4::read(&output)?;
    println!(
        "inventory={} hash={} bytes={}",
        verified.len(),
        p7p4::CTS,
        verified.len() * 90
    );
    Ok(())
}
