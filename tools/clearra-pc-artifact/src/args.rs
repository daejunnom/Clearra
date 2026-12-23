use std::path::PathBuf;

const MEMORY_BOUNDED_INDEX_LIMIT: usize = u32::MAX as usize - 1;

use clearra_pc_graph::request::{RequestedSearchBackend, WorkerPolicy};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArtifactRule {
    SrsPlus,
    Srs,
}

impl ArtifactRule {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "srs-plus" | "srs+" => Some(Self::SrsPlus),
            "srs" => Some(Self::Srs),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SrsPlus => "srs-plus",
            Self::Srs => "srs",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArtifactScenario {
    Pco6p,
    TsarCannon,
    Empty4l,
}

impl ArtifactScenario {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pco-6p" | "pco6p" | "pco" => Some(Self::Pco6p),
            "tsar-cannon" | "tsar" => Some(Self::TsarCannon),
            "empty-4l" | "empty4l" | "4l" => Some(Self::Empty4l),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pco6p => "pco-6p",
            Self::TsarCannon => "tsar-cannon",
            Self::Empty4l => "empty-4l",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArtifactCountMode {
    All,
    Unique,
}

impl ArtifactCountMode {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "all" | "count-all" => Some(Self::All),
            "unique" | "count-unique" => Some(Self::Unique),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "count-all",
            Self::Unique => "count-unique",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArtifactArgs {
    pub profile_stages: bool,
    pub scenario: ArtifactScenario,
    pub scenarios: Vec<ArtifactScenario>,
    pub rule: ArtifactRule,
    pub count_mode: Option<ArtifactCountMode>,
    pub backend: RequestedSearchBackend,
    pub workers: usize,
    pub use_all_logical_processors: bool,
    pub cpu_warmup: bool,
    pub max_patterns: Option<usize>,
    pub max_candidates: usize,
    pub max_frontier_states: usize,
    pub allow_fallback: bool,
    pub emit_fumen: bool,
    pub output_directory: PathBuf,
    pub sfinder_html: Option<PathBuf>,
}

impl ArtifactArgs {
    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut scenarios = Vec::new();
        let mut profile_stages = false;
        let mut rule = ArtifactRule::SrsPlus;
        let mut count_mode = None;
        let mut backend = RequestedSearchBackend::Auto;
        let mut workers = None;
        let mut use_all_logical_processors = false;
        let mut cpu_warmup = false;
        let mut max_patterns = None;
        let mut max_candidates = MEMORY_BOUNDED_INDEX_LIMIT;
        let mut max_frontier_states = MEMORY_BOUNDED_INDEX_LIMIT;
        let mut allow_fallback = true;
        let mut emit_fumen = true;
        let mut output_directory = None;
        let mut sfinder_html = None;
        let mut arguments = arguments.into_iter();

        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--profile-stages" => profile_stages = true,
                "--scenario" => {
                    let value = required_value(&mut arguments, "--scenario")?;
                    scenarios.push(
                        ArtifactScenario::parse(&value)
                            .ok_or_else(|| format!("unsupported scenario: {value}"))?,
                    );
                }
                "--count" => {
                    let value = required_value(&mut arguments, "--count")?;
                    count_mode = Some(
                        ArtifactCountMode::parse(&value)
                            .ok_or_else(|| format!("unsupported count mode: {value}"))?,
                    );
                }
                "--rule" => {
                    let value = required_value(&mut arguments, "--rule")?;
                    rule = ArtifactRule::parse(&value)
                        .ok_or_else(|| format!("unsupported rule profile: {value}"))?;
                }
                "--backend" => {
                    let value = required_value(&mut arguments, "--backend")?;
                    backend = RequestedSearchBackend::parse(&value)
                        .filter(|backend| {
                            matches!(
                                backend,
                                RequestedSearchBackend::Cpu | RequestedSearchBackend::Auto
                            )
                        })
                        .ok_or_else(|| {
                            format!("unsupported backend: {value} (expected auto or cpu)")
                        })?;
                }
                "--workers" => {
                    workers = Some(parse_positive_usize(
                        &required_value(&mut arguments, "--workers")?,
                        "--workers",
                    )?);
                }
                "--use-all-cpu-threads" => use_all_logical_processors = true,
                "--cpu-warmup" => cpu_warmup = true,
                "--max-patterns" => {
                    max_patterns = Some(parse_positive_usize(
                        &required_value(&mut arguments, "--max-patterns")?,
                        "--max-patterns",
                    )?);
                }
                "--max-candidates" => {
                    max_candidates = parse_positive_usize(
                        &required_value(&mut arguments, "--max-candidates")?,
                        "--max-candidates",
                    )?;
                }
                "--max-frontier-states" => {
                    max_frontier_states = parse_positive_usize(
                        &required_value(&mut arguments, "--max-frontier-states")?,
                        "--max-frontier-states",
                    )?;
                }
                "--no-fallback" => allow_fallback = false,
                "--skip-fumen" => emit_fumen = false,
                "--output-dir" => {
                    output_directory = Some(PathBuf::from(required_value(
                        &mut arguments,
                        "--output-dir",
                    )?));
                }
                "--sfinder-html" => {
                    sfinder_html = Some(PathBuf::from(required_value(
                        &mut arguments,
                        "--sfinder-html",
                    )?));
                }
                "--help" | "-h" => return Err(usage().to_owned()),
                unknown => return Err(format!("unknown argument: {unknown}\n{}", usage())),
            }
        }

        if scenarios.is_empty() {
            scenarios.push(ArtifactScenario::Pco6p);
        }
        if scenarios.len() > 1 && sfinder_html.is_some() {
            return Err("--sfinder-html is available only for a single scenario".to_owned());
        }
        let scenario = scenarios[0];
        let logical_processors = WorkerPolicy::hardware_worker_limit();
        let default_worker_limit =
            WorkerPolicy::default_worker_limit_for_hardware(logical_processors);
        let workers = workers.unwrap_or(if use_all_logical_processors {
            logical_processors
        } else {
            default_worker_limit
        });
        if workers > logical_processors {
            return Err(format!(
                "--workers {workers} exceeds the hard logical processor limit {logical_processors}"
            ));
        }
        if workers > default_worker_limit && !use_all_logical_processors {
            return Err(format!(
                "--workers {workers} uses the reserved logical processor; pass --use-all-cpu-threads to opt in"
            ));
        }
        let output_directory =
            output_directory.ok_or_else(|| format!("--output-dir is required\n{}", usage()))?;
        Ok(Self {
            profile_stages,
            scenario,
            scenarios,
            rule,
            count_mode,
            backend,
            workers,
            use_all_logical_processors,
            cpu_warmup,
            max_patterns,
            max_candidates,
            max_frontier_states,
            allow_fallback,
            emit_fumen,
            output_directory,
            sfinder_html,
        })
    }
}

fn required_value(
    arguments: &mut impl Iterator<Item = String>,
    option: &str,
) -> Result<String, String> {
    arguments
        .next()
        .ok_or_else(|| format!("{option} requires a value"))
}

fn parse_positive_usize(value: &str, option: &str) -> Result<usize, String> {
    let parsed = value
        .parse::<usize>()
        .map_err(|_| format!("{option} requires a positive integer: {value}"))?;
    if parsed == 0 {
        return Err(format!("{option} must be at least 1"));
    }
    Ok(parsed)
}

fn usage() -> &'static str {
    "usage: clearra-pc-artifact --output-dir PATH [--scenario pco-6p|tsar-cannon|empty-4l]... [--rule srs-plus|srs] [--count all|unique] [--backend auto|cpu] [--profile-stages] [--workers N] [--use-all-cpu-threads] [--cpu-warmup] [--max-patterns N] [--max-candidates N] [--max-frontier-states N] [--sfinder-html PATH] [--skip-fumen] [--no-fallback]"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_exporters_reject_removed_backends_even_when_fallback_is_enabled() {
        for backend in ["gpu", "Hybrid"] {
            let error = ArtifactArgs::parse(
                ["--backend", backend, "--output-dir", "out"].map(String::from),
            )
            .expect_err("an unsupported backend must not silently select CPU");
            assert!(error.contains(&format!("unsupported backend: {backend}")));
        }
        for option in [
            "--gpu-device",
            "--list-gpu-devices",
            "--probe-gpu-warmup",
            "--prewarm-gpu",
        ] {
            let error = ArtifactArgs::parse([option, "--output-dir", "out"].map(String::from))
                .expect_err("retired options must not bypass normal export");
            assert!(error.starts_with("unknown argument:"));
        }
    }

    #[test]
    fn cpu_export_keeps_worker_limits_and_opt_in() {
        let parse = |backend: &str| {
            ArtifactArgs::parse(
                [
                    "--backend",
                    backend,
                    "--output-dir",
                    "out",
                    "--use-all-cpu-threads",
                    "--cpu-warmup",
                ]
                .map(String::from),
            )
        };
        for backend in ["auto", "cpu"] {
            let args = parse(backend).expect("supported backend");
            assert_eq!(args.backend.as_str(), backend);
            assert!(args.use_all_logical_processors && args.cpu_warmup);
            assert_eq!(args.workers, WorkerPolicy::hardware_worker_limit());
        }
        let args = ArtifactArgs::parse(["--output-dir", "out"].map(String::from)).unwrap();
        assert_eq!(args.workers, WorkerPolicy::default_worker_limit());
        let excessive = (WorkerPolicy::hardware_worker_limit() + 1).to_string();
        let error = ArtifactArgs::parse(
            [
                "--output-dir",
                "out",
                "--workers",
                &excessive,
                "--use-all-cpu-threads",
            ]
            .map(String::from),
        )
        .expect_err("opt-in must still enforce the hardware limit");
        assert!(error.contains("hard logical processor limit"));
    }
}
