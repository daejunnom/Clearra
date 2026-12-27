use crate::{
    args::{
        ContinueArgs, ConvertArgs, CoverArgs, FailedQueueArgs, PcArgs, PcScenarioArgs, SetupArgs,
        VerifyArgs,
    },
    args::{PathArgs, PercentArgs, RulesArgs, ScoringArgs},
    error::CliErrorCode,
    output::{
        CliOutput, OutputVerbosity, RenderFormat, RenderFormatSelectionError, RenderFormatSelector,
        SolutionArtifactOutputFormat, SolutionArtifactOutputRequest,
    },
    typed_document_utility_cli::typed_document_subcommand,
};
use clearra_i18n::{LanguageId, LanguageResolver};
#[cfg(not(feature = "gui-only"))]
use clearra_i18n::{TranslationCatalog, TranslationKey};

use super::{cli_command_parser, parse_option_value::option_value};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedCliInvocation {
    format: RenderFormat,
    language: LanguageId,
    output_verbosity: OutputVerbosity,
    verbose_paths: bool,
    include_solution_data: bool,
    solution_stdout_format: Option<SolutionArtifactOutputFormat>,
    solution_artifact_output: Option<SolutionArtifactOutputRequest>,
    explicit_ties: ExplicitTieOptions,
    command: ParsedCliCommand,
}

impl ParsedCliInvocation {
    pub fn new(format: RenderFormat, language: LanguageId, command: ParsedCliCommand) -> Self {
        Self {
            format,
            language,
            output_verbosity: OutputVerbosity::Default,
            verbose_paths: false,
            include_solution_data: false,
            solution_stdout_format: None,
            solution_artifact_output: None,
            explicit_ties: ExplicitTieOptions::default(),
            command,
        }
    }
}
impl ParsedCliInvocation {
    pub fn with_solution_stdout_format(
        mut self,
        solution_stdout_format: Option<SolutionArtifactOutputFormat>,
    ) -> Self {
        self.solution_stdout_format = solution_stdout_format;
        self
    }
}
impl ParsedCliInvocation {
    pub fn with_output_verbosity(mut self, output_verbosity: OutputVerbosity) -> Self {
        self.output_verbosity = output_verbosity;
        self
    }
}
impl ParsedCliInvocation {
    pub fn with_verbose_paths(mut self, verbose_paths: bool) -> Self {
        self.verbose_paths = verbose_paths;
        self
    }
}
impl ParsedCliInvocation {
    pub fn with_solution_data(mut self, include_solution_data: bool) -> Self {
        self.include_solution_data = include_solution_data;
        self
    }
}
impl ParsedCliInvocation {
    pub fn with_solution_artifact_output(
        mut self,
        solution_artifact_output: Option<SolutionArtifactOutputRequest>,
    ) -> Self {
        self.solution_artifact_output = solution_artifact_output;
        self
    }
}
impl ParsedCliInvocation {
    pub fn with_explicit_ties(mut self, explicit_ties: ExplicitTieOptions) -> Self {
        self.explicit_ties = explicit_ties;
        self
    }
}
impl ParsedCliInvocation {
    pub fn format(&self) -> RenderFormat {
        self.format
    }
}
impl ParsedCliInvocation {
    pub fn language(&self) -> LanguageId {
        self.language
    }
}
impl ParsedCliInvocation {
    pub fn output_verbosity(&self) -> OutputVerbosity {
        self.output_verbosity
    }
}
impl ParsedCliInvocation {
    pub fn verbose_paths(&self) -> bool {
        self.verbose_paths
    }
}
impl ParsedCliInvocation {
    pub fn include_solution_data(&self) -> bool {
        self.include_solution_data
    }
}
impl ParsedCliInvocation {
    pub fn solution_artifact_output(&self) -> Option<&SolutionArtifactOutputRequest> {
        self.solution_artifact_output.as_ref()
    }
}
impl ParsedCliInvocation {
    pub const fn solution_stdout_format(&self) -> Option<SolutionArtifactOutputFormat> {
        self.solution_stdout_format
    }
}
impl ParsedCliInvocation {
    pub const fn explicit_ties(&self) -> &ExplicitTieOptions {
        &self.explicit_ties
    }
}
impl ParsedCliInvocation {
    pub fn into_command(self) -> ParsedCliCommand {
        self.command
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ParsedCliCommand {
    LegalBoard(Vec<String>),
    ReachabilityPack(Vec<String>),
    Tablebase(Vec<String>),
    Pc(PcArgs),
    PcScenario(PcScenarioArgs),
    Path(PathArgs),
    Percent(PercentArgs),
    FailedQueue(FailedQueueArgs),
    Setup(SetupArgs),
    Cover(CoverArgs),
    Rules(RulesArgs),
    Scoring(ScoringArgs),
    Convert(ConvertArgs),
    Continue(ContinueArgs),
    Verify(VerifyArgs),
    Product(Vec<String>),
    Unsupported(String),
    Help(CliHelpTopic),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExplicitTieOptions {
    requested: bool,
    snapshot_path: Option<String>,
    cursor: Option<String>,
}

impl ExplicitTieOptions {
    pub const fn requested(&self) -> bool {
        self.requested
    }

    pub fn snapshot_path(&self) -> Option<&str> {
        self.snapshot_path.as_deref()
    }

    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    pub const fn active(&self) -> bool {
        self.requested || self.snapshot_path.is_some() || self.cursor.is_some()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CliHelpTopic {
    TopLevel,
    Pc,
    PcScenario,
    Path,
    Percent,
    FailedQueue,
    Setup,
    Cover,
    Rules,
    Scoring,
    Convert,
    Continue,
    SpinStructure,
    Product(ProductHelpTopic),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProductHelpTopic {
    RecoveryBuild,
    #[cfg(feature = "native-tools")]
    BoundaryRecovery,
    PcTiling,
    PcMinimals,
    PcPath,
    #[cfg(feature = "native-tools")]
    PcChance,
    PcScore,
    PcScoreFinder,
    PcScoreMinimals,
    #[cfg(feature = "native-tools")]
    PcSaves,
    #[cfg(feature = "native-tools")]
    PcBestSave,
    PcFailedQueue,
    #[cfg(feature = "native-tools")]
    PcAllSpinSolution,
    #[cfg(feature = "native-tools")]
    PcAllSpinPreservationChance,
    BuildV2,
    SetupScore,
    BuildProbability,
    #[cfg(feature = "native-tools")]
    Finesse,
    Damage,
    SpinFinder,
    Ren,
    Utility,
}

impl CliHelpTopic {
    #[cfg(feature = "gui-only")]
    pub fn into_output(self, _language: LanguageId) -> CliOutput {
        CliOutput::success("clearra pc | build | build-probability | setup | setup-finder | recovery build | damage | ren | spin-finder | spin-structure | utility")
    }

    #[cfg(not(feature = "gui-only"))]
    pub fn into_output(self, language: LanguageId) -> CliOutput {
        let catalog = TranslationCatalog::new(language);
        let title = catalog.get_or_fallback(
            &TranslationKey::new("cli.help.top_level"),
            "Clearra command line",
        );
        let download_hint = if matches!(self, Self::TopLevel) {
            match language {
                LanguageId::Ko => "\n킥테이블별 TB 다운로드·상태·삭제: clearra tablebase --help\nLegal-board 설치·검증·생성: clearra legal-board --help\n조건부 도달성 pack 설치·검증·생성: clearra reachability-pack --help",
                LanguageId::Ja => {
                    "\nキックテーブル別TBのダウンロード・状態確認・削除: clearra tablebase --help\nLegal-boardのインストール・検証・生成: clearra legal-board --help\n条件付き到達性packのインストール・検証・生成: clearra reachability-pack --help"
                }
                _ => "\nPer-kick-table TB downloads, status and removal: clearra tablebase --help\nLegal-board installation, verification and generation: clearra legal-board --help\nConditioned-reachability pack installation, verification and generation: clearra reachability-pack --help",
            }
        } else {
            ""
        };
        let worker_hint = match self {
            Self::Product(ProductHelpTopic::PcScore | ProductHelpTopic::PcScoreFinder | ProductHelpTopic::PcScoreMinimals) => match language {
                LanguageId::Ja => "\n自動実行は--use-all-cpu-threadsがない限り論理プロセッサを1個予約します。--workersで並列数を指定できます。ブラウザーでは管理側がNを保持し、各WASM子処理は1ワーカーを使用します。",
                _ => "\nOn CPU, automatic execution reserves one logical processor unless --use-all-cpu-threads is set. Use --workers N for a fixed width. Browser execution keeps N on the coordinator and uses one worker per isolated WASM child.",
            },
            _ => "",
        };
        #[cfg(feature = "native-tools")]
        let tool_hint = match (self, language) {
            (Self::TopLevel, LanguageId::Ja) => "\nfinesseの検索: clearra finesse search --base-mask HEX --target-mask HEX --height N (--queue QUEUE | --patterns PATTERN) [--hold empty|PIECE|--no-hold] [--pattern-knowledge both|oracle|visible-7] [--rule RULE]\nfinesseの評価: clearra finesse score --initial-mask HEX --height N --placements PIECE:rotation:x:y,... (--queue QUEUE | --patterns PATTERN) [--hold empty|PIECE|--no-hold] [--pattern-knowledge both|oracle|visible-7] [--rule RULE]",
            (Self::Pc, LanguageId::Ja) => "\nB2Bを維持できる解法の有無を調べる専用形式: `clearra pc allspin-sol --help`、`clearra pc allspin-pres-chance --help`",
            (Self::TopLevel, _) => "\nfinesse search: clearra finesse search --base-mask HEX --target-mask HEX --height N (--queue QUEUE | --patterns PATTERN) [--hold empty|PIECE|--no-hold] [--pattern-knowledge both|oracle|visible-7] [--rule RULE]\nfinesse score: clearra finesse score --initial-mask HEX --height N --placements PIECE:rotation:x:y,... (--queue QUEUE | --patterns PATTERN) [--hold empty|PIECE|--no-hold] [--pattern-knowledge both|oracle|visible-7] [--rule RULE]",
            (Self::Pc, _) => "\nDedicated existential B2B forms: `clearra pc allspin-sol --help` and `clearra pc allspin-pres-chance --help`",
            _ => "",
        };
        #[cfg(not(feature = "native-tools"))]
        let tool_hint = "";
        if language == LanguageId::Ja {
            return CliOutput::success(format!(
                "{title}\n{}{tool_hint}{download_hint}{worker_hint}",
                super::japanese_help_draft::help_body(self)
            ));
        }
        if let Self::Product(topic) = self {
            return CliOutput::success(format!("{title}\n{}{worker_hint}", topic.help_body()));
        }
        CliOutput::success(format!(
            "{title}\n{}{tool_hint}{download_hint}",
            match self {
                Self::TopLevel => {
                    "usage: clearra [--format text|json|ctk3|fumen] [--lang en|ko|ja] [--verbose] [--verbose-paths] [--include-solution-data] [--solution-output PATH] [--solution-artifact-format compact|json|ctk3|fumen] <pc|pc-scenario|pc-replay|percent|failed-queue|setup|setup-finder|build|build-probability|damage|spin-finder|ren|spin-structure|recovery|build-coverage|rules|scoring|convert|continue|utility|tablebase|legal-board|reachability-pack> [options]\nglobal options may appear before or after the command\nbuild-probability finesse: add --finesse inputs [--pattern-knowledge both|oracle|visible-7]\nspin-structure searches an unordered piece inventory and keeps Regular and Mini structures separate; it does not change spin-finder, damage, or ren\nspin-structure usage: --pieces IOTSZ [--spin-profile t-spins|t-spins-plus|all-mini|all-mini-plus|all-spin|all-spin-plus] [--lines any|0..4|1+..4+] [--height 4..24] [--fill-bottom N --fill-top N] [--minimality subset-minimal|minimum-piece-count] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--workers N|--auto-workers N] [--use-all-cpu-threads]\n--include-solution-data is a JSON-only host integration surface for exact document export data\n--solution-output atomically creates a new typed solution-set artifact; compact is the default and --solution-artifact-format selects compact, JSON, native CTK3, or native Fumen. Existing targets and symlink parents are rejected\nNative CTK3/Fumen encoding has no JavaScript, subprocess, network, or browser runtime dependency\nlegacy Clearra aliases: path=pc-replay, setup=setup-finder, cover=build-coverage\ntry opening preset: clearra pc --lines 2"
                }
                Self::Pc => {
                    "usage: clearra pc --lines 2 [--queue IOTSZJL] [--fixed|--observed] [--hold|--no-hold] [--queue-knowledge oracle|visible-7] [--objective all|unique] [--solution-probabilities] [--spin-profile t-spins|t-spins-plus|all-spin|all-spin-plus|all-mini|all-mini-plus] [--preserve-b2b] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--kick-profile-json JSON] [--backend auto|cpu] [--workers N|--cpu-threads N|--auto-workers N] [--use-all-cpu-threads] [--cpu-warmup] [--tablebase|--no-tablebase] [--legal-board|--no-legal-board] [--conditioned-reachability|--no-conditioned-reachability] [--build-dependency-dag|--no-build-dependency-dag] [--deterministic] [--max-candidates N] [--max-patterns N] [--max-memory-mib N] [--allow-backend-fallback|--no-backend-fallback]\nUse pc score for field averages, pc tiling for geometry, and pc minimals for minimum cover.\n--auto-workers caps adaptive CPU parallelism without forcing small searches onto the parallel path\nInstalled qualified legal-board and conditioned-reachability assets are used for eligible searches by default; disable either independently with no change to the requested results\npc tiling enumerates exact geometry tilings without BuildUp or probability calculation; results may include solutions that cannot be built, hold still determines the reachable supply multiset, and rule, scoring, B2B, visible-7, tablebase, legal-board, conditioned-reachability, dependency-DAG, and per-solution probability options are unavailable\nASC and ARS remain inspectable rule-registry profiles but are not runnable search choices until spawn reachability is implemented"
                }
                Self::PcScenario => {
                    "usage: clearra pc-scenario --fixture tests/fixtures/pc/scenario_simple_4l.json [--verify-expected] [--solution-probabilities] [--backend auto|cpu] [--workers N|--cpu-threads N] [--use-all-cpu-threads] [--cpu-warmup]\n   or: clearra pc-scenario --field 0x... --queue IOTSZJ --max-pieces 6 [--solution-probabilities] [--rule srs-plus|srs|srs-x|jstris-180|asc|ars|no-kick] [--kick-profile-json JSON] [--workers N|--cpu-threads N] [--use-all-cpu-threads] [--cpu-warmup] [--deterministic] [--max-candidates N] [--max-patterns N] [--max-memory-mib N] [--allow-backend-fallback|--no-backend-fallback]\ncompiles a scenario preset into a SearchProblem; per-solution probability output preserves canonical CLI solution order"
                }
                Self::Path => {
                    "usage: clearra pc-replay --lines 2 [--queue IIOOO] [--fixed|--observed] [--no-hold]\nreturns one retained representative replay"
                }
                Self::Percent => {
                    "usage: clearra percent --queue IOTSZ [--observed|--bag-aligned|--fixed] [--min-len N] [--max-patterns N] [--failed-count N]"
                }
                Self::FailedQueue => {
                    "usage: clearra failed-queue --lines 4 [--patterns P7P3 | --queue IOTSZJL --fixed|--observed] [--hold|--no-hold] [--queue-knowledge oracle|visible-7] [--rule srs-plus|srs|srs-x|jstris-180] [--backend auto|cpu] [--workers N|--cpu-threads N|--auto-workers N] [--tablebase|--no-tablebase] [--build-dependency-dag|--no-build-dependency-dag] [--failed-count N]\nreturns the exact complement of queues that reach the requested reverse-search PC target; omitted --failed-count materializes every failed queue"
                }
                Self::Setup => {
                    "usage: clearra setup-finder --remaining IOTSZJL [--initial-hold empty|I|O|T|S|Z|J|L] [--mode oracle] [--queue-knowledge oracle|visible-7] [--next-cycle-remaining IOTS] [--rule srs-plus|srs|srs-x|jstris-180] [--priority all|build|pc] [--setup-length auto|longer|shorter] [--max-setup-pieces 1..10] [--workers N|--cpu-threads N|--auto-workers N] [--use-all-cpu-threads] [--tablebase|--no-tablebase] [--legal-board|--no-legal-board] [--conditioned-reachability|--no-conditioned-reachability] [--allow-post-cycle-borrow]\n   or: clearra setup-finder --remaining TI --mode qb --qb OS [--queue-knowledge oracle|visible-7] [--next-cycle-remaining OOSITZ] [--initial-hold empty|I|O|T|S|Z|J|L] [--rule srs-plus|srs|srs-x|jstris-180] [--priority all|build|pc] [--setup-length auto|longer|shorter] [--max-setup-pieces 1..10] [--workers N|--cpu-threads N|--auto-workers N] [--use-all-cpu-threads] [--tablebase|--no-tablebase] [--legal-board|--no-legal-board] [--conditioned-reachability|--no-conditioned-reachability]\nfinds partial PC builds; 'setup' remains a legacy alias. --remaining is the unordered inventory before the next bag boundary and determines the PC cycle before any hold separation. At most one piece kind may appear twice; that duplicated piece is automatically placed in initial hold and still counts toward the cycle. --initial-hold remains a CLI-only explicit override and removes one matching piece from the same inventory. --qb accepts an exact next-bag prefix or queue pattern and enables queue-based setup generation. Exact OS means O first and S second, with the other five bag pieces randomly ordered; [OS]! permits OS or SO. Remaining count plus QB sequence length may be at most 11. QB supply is independent from --queue-knowledge, which selects full-future oracle coverage or an exact visible-seven action policy. --next-cycle-remaining independently constrains the exact hold plus bag remainder left after this PC and is valid in oracle or QB mode. --tablebase is opt-in and fails closed until the selected profile's 4-line SetupSearch target has full-solution and differential qualification; failure never starts the standard offline search automatically. Installed qualified legal-board and conditioned-reachability assets are used for eligible searches by default; absent, invalid or out-of-scope assets keep the standard exact search. --rule selects the kick table used for every setup and completion BuildUp check. Setup search defaults to the process-visible logical processor count minus one; --auto-workers lowers that adaptive ceiling without forcing fixed parallel execution; --use-all-cpu-threads explicitly removes the reserved processor. --max-setup-pieces defaults to 9; use 10 to include complete PC solutions. Priority all ranks joint Build x PC coverage. Setup length is independent; auto favors longer setups for all/build and shorter setups for pc"
                }
                Self::Cover => {
                    "usage: clearra build-coverage [--template name|--template-json json|--template-file path] [--export-template-json]\nevaluates Clearra typed build templates"
                }
                Self::Rules => {
                    "usage: clearra rules <list|inspect|verify|import|export> [--profile id] [--input json]"
                }
                Self::Scoring => {
                    "usage: clearra scoring <list|inspect|import|export> [--profile id] [--input json]"
                }
                Self::Convert => {
                    "usage: clearra convert --from fumen-like --to text|json --input <v115@...>"
                }
                Self::Continue => "usage: clearra continue <token>",
                Self::SpinStructure => {
                    "usage: clearra spin-structure search --pieces IOTSZ [common options]\n   or: clearra spin-structure cover --pieces IOTSZ [--objective min-cover] [--max-patterns 1..4294967295] [common options] [--ties --tie-snapshot PATH]\n   or: clearra spin-structure guaranteed --pieces IOTSZ [--final-piece T] [--max-patterns 1..4294967295] [--dependency-report|--no-dependency-report] [common options]\ncommon options: [--board-mask-v1 HEX | --board-mask HEX] [--height 4..24] [--fill-bottom N --fill-top N] [--lines any|0..4|1+..4+] [--spin-profile t-spins|t-spins-plus|all-mini|all-mini-plus|all-spin|all-spin-plus] [--minimality subset-minimal|minimum-piece-count] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--workers N|--auto-workers N] [--use-all-cpu-threads]\nAll routes search an unordered no-hold inventory on CPU with backend fallback disabled. Queue/pattern, hold, GPU, tablebase, and explicit memory options are unavailable. Search returns the ordinary spin-structure family. Cover returns the exact minimum spin-structure portfolio; without --ties its deterministically ordered first portfolio is rendered, while explicit --ties --tie-snapshot PATH pages every equal-cardinality optimum. Guaranteed returns the ordinary guaranteed spin-structure family whose structure accepts every unique non-target order with the final piece last. Regular and Mini results remain separate partitions, and repeated piece letters preserve multiplicity."
                }
                Self::Product(_) => unreachable!("product help returned above"),
            }
        ))
    }
}

#[cfg(not(feature = "gui-only"))]
impl ProductHelpTopic {
    fn help_body(self) -> &'static str {
        match self {
            Self::RecoveryBuild => {
                "usage: clearra recovery build --start-mask HEX --middle-mask HEX --result-mask HEX --height 1..24 --first-supply EXPR --second-supply EXPR [--max-early auto|N] [--allow-piece-exchange|--no-piece-exchange] [--hold|--no-hold] [--preserve-b2b|--no-preserve-b2b] [--initial-b2b 0|1] [--rule RULE] [--spin-profile PROFILE]
The two expressions independently use the canonical queue-or-pattern grammar. Start is existing material; middle is an additional Build region; result is an additional region after completed middle rows clear. Source order and hold continue across the two inputs. Auto permits every structurally feasible early count without a state/pattern work cutoff. Different-piece repayment changes the distribution of piece kinds between targets, never actual supplied shapes or total consumed counts. B2B is checked on every actual combined-path clear, including deferred middle placements, not used as an isolated-middle candidate prune. Returned supply-pair probabilities are exhaustive on success; normal/recovery examples are representative witnesses, NOT an exhaustive solution list. This is full-future queue knowledge, not see-n policy proof. Cancellation or resource failure is not reported as no-path. Use the legacy recovery boundary route only for explicit role diagrams."
            }
            #[cfg(feature = "native-tools")]
            Self::BoundaryRecovery => {
                "usage: clearra recovery boundary --initial-board-mask HEX --target-board-mask HEX --height 1..25 --queue REFERENCE --stage-one-count N [--placements N|auto] [--stage-one-board-mask HEX] [--role-mask POSITION:HEX ...] [--queue-pattern PATTERN --max-pattern-evaluations N|unlimited --max-total-states N|unlimited] [--max-early-placements N|auto] [--borrow-role-position N --borrow-placement-mask HEX] [--hold|--no-hold] [--rule RULE] [--spin-profile PROFILE] [--initial-b2b 0|1] [--preserve-b2b] [--preserve-b2b-bag N ...] [--preserve-b2b-stage-one] [--preserve-b2b-stage-two] [--max-states N|unlimited]
The queue is a continuous 2..65535-piece source. --max-early-placements N allows 0 through the declared second-stage role count and counts locks even after their cells clear. With no borrow options, every matching second-stage role is eligible and source tokens may fill matching roles across the boundary. The legacy borrow options explicitly restrict one role and require N<=1. --preserve-b2b checks every actual combined-path lock, including delayed first-stage completion; it is not a first-stage candidate-generation filter. Omitted --placements (or auto) checks every cell-conservation-compatible prefix; unused tokens remain lookahead. Exact role masks determine their own count. Normal connection is proven across all candidate counts before classifying any additional recovery. Omitted state limits (or unlimited) have no algorithmic state cutoff; cancellation and host resource protection remain active. The stage-one target is remaining initial/stage-one provenance after actual clears, excluding borrowed stage-two cells; omission keeps an empty checkpoint. Repeat --role-mask for every required placement role to require exact four-cell lock-time geometry. With one early placement, select a second-stage role; its mask supplies the borrow placement, or give --borrow-placement-mask when roles are omitted. --preserve-b2b-bag independently enables B2B preservation for a one-based supply bag position, counting bags within each stage; partial bags restart at the stage boundary. The whole-stage flags remain accepted for older commands. Optional --queue-pattern computes weighted normal, additional recovery, and unresolved probabilities over complete seven-piece bags. It requires every reference bag and stage to be complete, all placement roles specified, and at most 100000 pattern identities. Pattern permutations keep roles fixed while reordering supply tokens by bag. Both modes use full future queue knowledge, preserve supply/hold/B2B continuity, and report incomplete separately from no path. Neither mode proves see-n playability."
            }
            Self::PcTiling => {
                "usage: clearra pc tiling --lines 2 [--patterns PATTERN | --queue QUEUE] [--no-hold] [--backend auto|cpu] [--workers N|--auto-workers N] [--use-all-cpu-threads] [--cpu-warmup] [--max-patterns N] [--max-nodes N] [--max-frontier-states N] [--max-candidates N] [--max-memory-mib N] [--allow-backend-fallback|--no-backend-fallback]\n   or: clearra pc tiling --board-mask HEX --height 1..6 --pieces N --lines same-as-height [--patterns PATTERN | --queue QUEUE] [--hold empty|PIECE|--no-hold] [backend/resource options]\nRuns the dedicated PC tiling search and returns the exact supply-compatible geometry tiling family. BuildUp, reachability, coverage, probability, rule, spin, B2B, score, visible-7, tablebase, dependency-DAG, and execution-constraint semantics are unavailable. Results may include tilings that cannot be built."
            }
            Self::PcMinimals => {
                "usage: clearra pc minimals --lines 2 [--patterns PATTERN | --queue IOTSZJL] [--hold|--no-hold] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--backend auto|cpu] [--workers N|--auto-workers N] [--tablebase|--no-tablebase] [--max-patterns N] [--max-nodes N] [--max-frontier-states N] [--max-candidates N]\n   or: clearra pc minimals --board-mask HEX --height 1..6 --pieces N --lines same-as-height [--patterns PATTERN | --queue QUEUE] [--hold empty|PIECE|--no-hold] [search options]\n   or: clearra pc pinned-minimals [the same PC source options] --required-format ctk3|fumen --required-document DOCUMENT [--expected-source-set-hash cts1:HEX]\nRuns the dedicated minimum-solution search and returns the exact query-bound minimum cover after complete source-coverage replay. The pinned command selects colored drawings from a prior complete all-solutions result, regenerates the full source and fails if a drawing is absent or ambiguous. Its optional source-set hash rejects stale selections. Explicit memory caps, scoring, tiling-only, visible-7, and dependency-DAG semantics are unavailable. --pin-key KEY remains a legacy advanced minimals input. --tablebase uses only an exact qualified candidate family and never starts offline fallback automatically."
            }
            Self::PcPath => {
                "usage: clearra pc path --lines 2|4|6 (--queue QUEUE | --patterns PATTERN) [--hold|--no-hold] [--rule RULE] [--tablebase|--no-tablebase] [search options]\n   or: clearra pc path --board-mask HEX --height 1..6 --pieces N --lines same-as-height (--queue QUEUE | --patterns PATTERN) [--hold empty|PIECE|--no-hold] [--rule RULE] [--tablebase|--no-tablebase] [search options]\nRuns the dedicated complete replay-path search with objective all and count all. Every witness preserves its placements, source sequence, hold/cursor transitions, consumed-piece count, and line clears. --tablebase uses only an exact qualified candidate family and never starts offline fallback automatically. This is not an optimal-portfolio tie set and exposes no tie metadata or portfolio cursor."
            }
            #[cfg(feature = "native-tools")]
            Self::PcChance => {
                "usage: clearra pc chance --lines 2 [--patterns PATTERN | --queue IOTSZJL] [--hold|--no-hold] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--backend auto|cpu] [--workers N|--auto-workers N] [--max-patterns N]\nRuns the dedicated PC probability search and returns its complete queue probability. The top-level chance and percent commands remain legacy-compatible generic results."
            }
            Self::PcScore => {
                "usage: clearra pc score --lines 2 [--patterns PATTERN | --queue IOTSZJL] [--hold|--no-hold] [--score-profile tetrio|guideline|jstris-ultra] [--spin-profile disabled|t-spin-simple|t-spins|t-spins-plus|all-spin|all-spin-plus|all-mini|all-mini-plus] [--initial-b2b N] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--workers N|--auto-workers N] [--use-all-cpu-threads] [--cpu-warmup] [--tablebase|--no-tablebase]\n   or: clearra pc score --board-mask HEX --height 1..24 --pieces N --lines same-as-height [--patterns PATTERN | --queue QUEUE] [score options] [CPU worker options] [--tablebase|--no-tablebase]\n--tablebase replaces only the qualified complete candidate source and preserves this score reducer; it never starts offline fallback automatically. Sources use the 65,535-piece queue identity range and one factorized pattern expression. Symbolic patterns retain their complete universe; board representation and memory admission determine executable requests. Returns the PC field-average score result. Scores use a basic approximation and are not profile-specific exact values."
            }
            Self::PcScoreFinder => {
                "usage: clearra pc score-finder --lines 2|4|6 --queue QUEUE [--hold|--no-hold] [--initial-b2b 0|1] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--workers N|--auto-workers N] [--use-all-cpu-threads] [--cpu-warmup] [--ties]\n   or: clearra pc score-finder --board-mask HEX --height 1..24 --pieces N --lines same-as-height --queue QUEUE [--hold empty|PIECE|--no-hold] [--initial-b2b 0|1] [--rule RULE] [CPU worker options] [--ties]\nRuns the dedicated fixed-queue maximum-score search with the owned jstris-ultra score profile and t-spins spin profile. Highest-score equality and ordering use integer score only; attack is informational and never breaks a tie. The ordinary result has no portfolio tie metadata. Explicit --ties renders every equal highest-score witness as ordinary family entries and does not accept --tie-snapshot."
            }
            Self::PcScoreMinimals => {
                "usage: clearra pc score-minimals --lines 2 [--patterns PATTERN | --queue IOTSZJL] [--hold|--no-hold] [--score-profile tetrio|guideline|jstris-ultra] [--spin-profile disabled|t-spin-simple|t-spins|t-spins-plus|all-spin|all-spin-plus|all-mini|all-mini-plus] [--initial-b2b N] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--workers N|--auto-workers N] [--use-all-cpu-threads] [--cpu-warmup] [--tablebase|--no-tablebase] [--ties --tie-snapshot PATH]\n   or: clearra pc score-minimals --board-mask HEX --height 1..24 --pieces N --lines same-as-height [--patterns PATTERN | --queue QUEUE] [score options] [CPU worker options] [--tablebase|--no-tablebase] [--ties --tie-snapshot PATH]\nRuns the score-only B-option highest-score minimum-set search. --tablebase replaces only the qualified complete candidate source and preserves the score-only reducer; it never starts offline fallback automatically. Score equality, eligibility, ordering, portfolio membership, and deterministic selection never use attack; attack is informational only. Without --ties the deterministically ordered first portfolio is rendered. The explicit --ties path creates a restartable exact snapshot so every equal-cardinality optimal portfolio can be paged with `clearra continue --tie-snapshot PATH --tie-cursor TOKEN`."
            }
            #[cfg(feature = "native-tools")]
            Self::PcSaves => {
                "usage: clearra pc saves --lines 2|4|6 [--patterns PATTERN] [--hold|--no-hold] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [search options]\n   or: clearra pc saves --board-mask HEX --height 1..6 --pieces N --lines same-as-height [--patterns PATTERN] [--hold empty|PIECE|--no-hold]\nReturns save groups. Each group is terminal hold plus the active-bag remainder multiset, deduplicated once per source pattern, with whole-universe unconditional probability and conditional probability among successful PC queues. Exact queues, observed/visible-seven sources, explicit memory caps, scoring, tiling, and per-solution probabilities fail closed because they do not provide the required fixed bag-boundary authority."
            }
            #[cfg(feature = "native-tools")]
            Self::PcBestSave => {
                "usage: clearra pc best-save --lines 2|4|6 [--patterns PATTERN] [--hold|--no-hold] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [search options]\n   or: clearra pc best-save --board-mask HEX --height 1..6 --pieces N --lines same-as-height [--patterns PATTERN] [--hold empty|PIECE|--no-hold]\nReturns the best save groups using the documented save weights. The lexicographic key is weighted total (T6/I4/O3/J1/L1/S0/Z0), then min(J,L), then whole-universe unconditional exact group probability. Every exact tied winner is an ordinary list entry; this result never uses portfolio tie semantics. Input authority restrictions match PC saves: fixed bag-boundary provenance is required, while exact queues and observed/visible-seven sources fail closed."
            }
            Self::PcFailedQueue => {
                "usage: clearra pc failed-queue --lines 4 [--patterns P7P3 | --queue IOTSZJL] [--failed-count N]\nRuns the dedicated failed-queue search. The top-level failed-queue and failed_queue commands remain legacy-compatible generic Percent requests."
            }
            #[cfg(feature = "native-tools")]
            Self::PcAllSpinSolution => {
                "usage: clearra pc allspin-sol --lines 2|4|6 --queue QUEUE --spin-profile t-spins|t-spins-plus|all-spin|all-spin-plus|all-mini|all-mini-plus [--no-hold] [search options]\n   or: clearra pc allspin-sol --board-mask HEX --height 1..6 --pieces N [--lines same-as-height] --queue QUEUE --spin-profile PROFILE [--no-hold] [search options]\nsearch options: [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--backend auto|cpu] [--workers N|--auto-workers N] [--use-all-cpu-threads] [--cpu-warmup] [--tablebase|--no-tablebase] [--build-dependency-dag|--no-build-dependency-dag] [--max-patterns N] [--max-nodes N] [--max-frontier-states N] [--max-candidates N] [--max-memory-mib N] [--allow-backend-fallback|--no-backend-fallback]\nRuns inverse-lock-clear PC search for exactly one fixed original queue and returns a deterministic B2B-preserving witness when one exists. The denominator is exactly one original materialized queue; hold/path multiplicity is not counted. The optional board-mask/height/pieces trio is an initial field; the clear-to-empty goal remains implicit and no target-field input exists. If --lines accompanies the trio it must equal --height. This form is oracle-fixed and rejects FILE/local paths, visible-7, score/objective selection, scenario hold-slot overrides, and caller-supplied --preserve-b2b. Clearra uses the selected explicit six-profile spin/replay contract."
            }
            #[cfg(feature = "native-tools")]
            Self::PcAllSpinPreservationChance => {
                "usage: clearra pc allspin-pres-chance --lines 2|4|6 --patterns PATTERN --spin-profile t-spins|t-spins-plus|all-spin|all-spin-plus|all-mini|all-mini-plus [--no-hold] [search options]\n   or: clearra pc allspin-pres-chance --board-mask HEX --height 1..6 --pieces N [--lines same-as-height] --patterns PATTERN --spin-profile PROFILE [--no-hold] [search options]\nsearch options: [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--backend auto|cpu] [--workers N|--auto-workers N] [--use-all-cpu-threads] [--cpu-warmup] [--tablebase|--no-tablebase] [--build-dependency-dag|--no-build-dependency-dag] [--max-patterns N] [--max-nodes N] [--max-frontier-states N] [--max-candidates N] [--max-memory-mib N] [--allow-backend-fallback|--no-backend-fallback]\nRuns inverse-lock-clear PC search over the original materialized queue pattern and returns the existential B2B-preserving numerator, original-queue denominator, source probability, and completeness. Each original queue is counted once; hold/path multiplicity is not counted. The optional board-mask/height/pieces trio is an initial field; the clear-to-empty goal remains implicit and no target-field input exists. If --lines accompanies the trio it must equal --height. This form is oracle-fixed and rejects FILE/local paths, visible-7, score/objective selection, scenario hold-slot overrides, and caller-supplied --preserve-b2b. Clearra uses the selected explicit six-profile spin/replay contract."
            }
            Self::BuildV2 => {
                "usage: clearra build cover --base-mask HEX --target-mask HEX --height N (--queue QUEUE | --patterns PATTERN) [--source-pieces N] [--objective min-cover|max-probability-minimum] [Build execution options]\n   or: clearra build <setup|congruent|congruent-cover|setup-cover|setup-cover-percent|setup-cover-score> --target-format ctk3|fumen --target-document DOCUMENT (--queue QUEUE | --patterns PATTERN) [typed Build options]\n   or: clearra build evaluate <cover|minimals|score|b2b-cover|cover-percent> --solution-format ctk3|fumen --solution-document DOCUMENT (--queue QUEUE | --patterns PATTERN) [typed Build options]\nTarget-document and supplied-solution document inputs are nominally distinct and cannot be substituted for one another. Every form requires exactly one of --queue or --patterns and accepts --queue-knowledge oracle|visible-7, --hold PIECE|--no-hold, --rule RULE, --max-patterns N, --max-nodes N, --max-frontier-states N, --max-candidates N, --workers N|--auto-workers N|--use-all-cpu-threads, --cpu-warmup, --legal-board|--no-legal-board, and --conditioned-reachability|--no-conditioned-reachability. Objectives are closed per form under --objective all|unique|min-cover|max-probability-minimum|max-score-cover; minimum-cover is the only compatibility alias. Score forms alone accept --score-profile tetrio|guideline|jstris-ultra and --initial-b2b 0..65535. Exact portfolio forms (cover, congruent-cover, setup-cover, setup-cover-score, evaluate minimals, and evaluate score) expose additional alternatives only through explicit --ties --tie-snapshot PATH; ordinary families and probability results never do. Score equality and ordering never use attack. For build evaluate minimals, --pin-candidate N may repeat or --pin-solution-format ctk3|fumen and --pin-solution-document DOCUMENT may select mandatory supplied solutions; these forms are mutually exclusive. Typed Build is CPU-only in v0.8 and rejects --max-memory-mib until its finite response authority is implemented."
            }
            Self::SetupScore => {
                "usage: clearra setup score --document-format ctk3|fumen --document DOCUMENT (--setup-queue QUEUE | --setup-patterns PATTERN) (--solution-queue QUEUE | --solution-patterns PATTERN) [--clear 1..6] [--hold|--no-hold] [--score-profile tetrio|guideline|jstris-ultra] [--initial-b2b N] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--max-patterns N] [--workers N|--auto-workers N|--use-all-cpu-threads] [--legal-board|--no-legal-board] [--conditioned-reachability|--no-conditioned-reachability]\nSetup score uses the same two independent accelerator switches for its searches. Missing, invalid or out-of-scope assets keep the standard exact search. Setup score is CPU-only; backend fallback and GPU options are unavailable."
            }
            Self::BuildProbability => {
                "usage: clearra build-probability --base-mask HEX --target-mask HEX --height 1..24 (--queue QUEUE | --patterns PATTERN) [--hold empty|PIECE|--no-hold] [--source-pieces N] [--aggregate buildability|tiling|spin] [--result-mode all-solutions|complete-replay-paths|field-average-score|fixed-queue-maximum-score|highest-score-minimum-set|failed-queues] [--score-profile tetrio|guideline|jstris-ultra] [--initial-b2b N] [--failed-count N] [--solution-probabilities] [--spin-profile t-spins|t-spins-plus|all-spin|all-spin-plus|all-mini|all-mini-plus] [--preserve-b2b] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--build-dependency-dag|--no-build-dependency-dag] [--finesse off|inputs] [--pattern-knowledge both|oracle|visible-7] [--backend auto|cpu] [--workers N|--auto-workers N] [--use-all-cpu-threads] [--cpu-warmup] [--max-patterns N] [--max-candidates N] [--max-memory-mib N] [--allow-backend-fallback|--no-backend-fallback]\nReflection is automatic only when the base field, queue set and held piece are mirror-symmetric.\nEngine aggregation and result aggregation are separate concepts with an explicit compatibility matrix: every non-all result mode currently requires buildability aggregation and incompatible tiling/spin combinations fail closed. Complete replay paths are exhaustive operation/lock/clear witnesses. Replay and score result modes currently require existing and target cells within the bottom six rows; empty display rows above them are allowed. Taller occupied builds remain available through all-solutions, failed-queues, and build cover minimum portfolios. Field-average score reports every successful normalized field plus the whole materialized-universe score with failed patterns contributing zero. Fixed-queue maximum score requires one exact queue and keeps all score-only ties. Highest-score minimum set computes an exact minimum portfolio over every candidate tying each successful pattern's maximum score; attack is informational only. Failed queues are the exact complement of successful Build coverage and --failed-count bounds only the displayed examples. Minimum build portfolios use `clearra build cover --objective min-cover`. The primary metric remains full-future oracle build probability; --solution-probabilities includes exact per-solution probabilities, --spin-profile requires --aggregate spin or --preserve-b2b, --pattern-knowledge requires --finesse inputs, and tiling aggregation rejects rule, spin, B2B, dependency-DAG, per-solution probability, and finesse options."
            }
            #[cfg(feature = "native-tools")]
            Self::Finesse => {
                "usage: clearra finesse search --base-mask HEX --target-mask HEX --height N (--queue QUEUE | --patterns PATTERN) [--hold empty|PIECE|--no-hold] [--pattern-knowledge both|oracle|visible-7] [--rule RULE] [--workers N|--auto-workers N]\n   or: clearra finesse score --initial-mask HEX --height N --placements PIECE:rotation:x:y,... (--queue QUEUE | --patterns PATTERN) [--hold empty|PIECE|--no-hold] [--pattern-knowledge both|oracle|visible-7] [--rule RULE]\nFixed-placement scoring defaults to one worker. Explicit parallel scoring is unavailable on the native host."
            }
            Self::Damage => {
                "usage: clearra damage --board-mask HEX [--height 1..24] [--queue QUEUE | --patterns PATTERN] [--guarantee build|damage] [--guarantee-depth within|all] [--spin-sequence KIND:LINES:CATEGORY,...] [--representative-per-queue] [--hold|--no-hold] [--spin-profile disabled|t-spin-simple|t-spins|t-spins-plus|all-spin|all-spin-plus|all-mini|all-mini-plus] [--initial-combo 0..65535] [--initial-b2b 0..65535] [--preserve-b2b] [--minimum-damage 0..4294967295] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--workers N|--auto-workers N] [--use-all-cpu-threads]\nThe default spin profile is all-mini-plus. --minimum-damage selects at-least mode. Otherwise the maximum damage is returned.\n--guarantee build finds all common fields across the entire board. Omit --height for this option. --guarantee damage also requires a positive --minimum-damage on every queue. With --guarantee the default input is P7. Depth within allows early finishes. Depth all uses every lock.\nWith --guarantee build, --spin-sequence full:2:t,mini:1+:any requires both spins in order on every queue. Other locks may intervene. Each step takes full|mini|any, 0..4|1+..4+|any and t|other|any.\nFor ordinary --patterns searches, --representative-per-queue keeps one witness per successful queue."
            }
            Self::SpinFinder => {
                "usage: clearra spin-finder --board-mask HEX [--height 1..24] [--queue QUEUE | --patterns PATTERN] [--guarantee build|spin] [--guarantee-depth within|all] [--spin-sequence KIND:LINES:CATEGORY,...] [--representative-per-queue] [--hold|--no-hold] [--spin-profile t-spin-simple|t-spins|t-spins-plus|all-spin|all-spin-plus|all-mini|all-mini-plus] [--lines any|0..4|1+..4+] [--spin-category any|t|other] [--initial-combo 0..65535] [--initial-b2b 0..65535] [--preserve-b2b] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--workers N|--auto-workers N] [--use-all-cpu-threads]\nThe default spin profile is t-spins. --spin-category other requires an all-spin or all-mini profile.\n--guarantee build finds all common fields across the entire board. Omit --height for this option. --guarantee spin also requires the selected spin on every queue. With --guarantee the default input is P7. Depth within allows early finishes. Depth all uses every lock.\nWith --guarantee build, --spin-sequence full:2:t,mini:1+:any requires both spins in order on every queue. Other locks may intervene. Each step takes full|mini|any, 0..4|1+..4+|any and t|other|any.\nFor ordinary --patterns searches, --representative-per-queue keeps one witness per successful queue."
            }
            Self::Ren => {
                "usage: clearra ren --board-mask HEX --height 1..24 (--queue QUEUE | --patterns PATTERN) [--representative-per-queue] [--hold|--no-hold] [--rule srs-plus|srs|srs-x|jstris-180|no-kick] [--workers N|--auto-workers N] [--use-all-cpu-threads]\nFinds every canonical witness for the maximum REN of each queue. Initial complete rows do not count. Each lock must clear a line. If no first lock clears a line there is no solution. Hold starts empty and is enabled by default.\nFor ordinary --patterns searches, --representative-per-queue keeps one witness per successful queue."
            }
            Self::Utility => {
                "usage: clearra utility <sequence|sequence-dependencies|parity|render|to-gray|mirror|fumen> [options]\nUse a typed CTK3 or Fumen document with the selected operation."
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CliParseError {
    MissingValue {
        option: &'static str,
    },
    InvalidValue {
        option: &'static str,
        value: String,
    },
    UnsupportedFormat {
        value: String,
    },
    UnknownCommand {
        command: String,
    },
    UnknownOption {
        command: &'static str,
        option: String,
    },
}

impl CliParseError {
    pub fn into_output(self) -> CliOutput {
        match self {
            Self::MissingValue { option } => CliOutput::error(
                CliErrorCode::CliMissingValue,
                format!("option '{option}' requires a value"),
            ),
            Self::InvalidValue { option, value } => CliOutput::error(
                CliErrorCode::CliInvalidValue,
                format!("option '{option}' got invalid value '{value}'"),
            ),
            Self::UnsupportedFormat { value } => CliOutput::error(
                CliErrorCode::CliOutputFormatUnsupported,
                format!("output format '{value}' is not supported"),
            ),
            Self::UnknownCommand { command } => CliOutput::error(
                CliErrorCode::CliCommandUnknown,
                format!("unknown command '{command}'"),
            ),
            Self::UnknownOption { command, option } => CliOutput::error(
                CliErrorCode::CliUnknownOption,
                format!("command '{command}' does not accept '{option}'"),
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CliParser;

impl CliParser {
    pub fn parse<I, S>(args: I) -> Result<ParsedCliInvocation, CliParseError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut raw_args = args.into_iter().map(Into::into);
        let _binary_name = raw_args.next();

        let (
            format,
            language,
            output_verbosity,
            verbose_paths,
            include_solution_data,
            solution_stdout_format,
            solution_artifact_output,
            explicit_ties,
            args,
        ) = extract_global_options(raw_args.collect())?;
        let Some((command, command_args)) = args.split_first() else {
            validate_explicit_tie_options(
                &ParsedCliCommand::Help(CliHelpTopic::TopLevel),
                &explicit_ties,
            )?;
            return Ok(ParsedCliInvocation::new(
                format,
                language,
                ParsedCliCommand::Help(CliHelpTopic::TopLevel),
            )
            .with_output_verbosity(output_verbosity)
            .with_verbose_paths(verbose_paths)
            .with_solution_data(include_solution_data)
            .with_solution_stdout_format(solution_stdout_format)
            .with_solution_artifact_output(solution_artifact_output)
            .with_explicit_ties(explicit_ties));
        };

        let parsed_command = cli_command_parser::parse_command(command, command_args)?;
        validate_explicit_tie_options(&parsed_command, &explicit_ties)?;

        Ok(ParsedCliInvocation::new(format, language, parsed_command)
            .with_output_verbosity(output_verbosity)
            .with_verbose_paths(verbose_paths)
            .with_solution_data(include_solution_data)
            .with_solution_stdout_format(solution_stdout_format)
            .with_solution_artifact_output(solution_artifact_output)
            .with_explicit_ties(explicit_ties))
    }
}

type ExtractedGlobalOptions = (
    RenderFormat,
    LanguageId,
    OutputVerbosity,
    bool,
    bool,
    Option<SolutionArtifactOutputFormat>,
    Option<SolutionArtifactOutputRequest>,
    ExplicitTieOptions,
    Vec<String>,
);

fn extract_global_options(args: Vec<String>) -> Result<ExtractedGlobalOptions, CliParseError> {
    let mut format = None;
    let mut selected_language = None;
    let mut output_verbosity = OutputVerbosity::Default;
    let mut verbose_paths = false;
    let mut include_solution_data = false;
    let mut solution_stdout_format = None;
    let mut solution_output = None;
    let mut solution_artifact_format = None;
    let mut explicit_ties = ExplicitTieOptions::default();
    let mut routed_args = Vec::with_capacity(args.len());
    let mut index = 0;

    while index < args.len() {
        match args[index].as_str() {
            "--format" | "-f" => {
                let value = option_value(&args, index, "--format")?;
                let normalized = value.trim().to_ascii_lowercase().replace('_', "-");
                match normalized.as_str() {
                    // In a typed utility's arguments, GUI --format labels its
                    // input. Global output options can still precede the verb.
                    "ctk3" | "fumen"
                        if args[index] == "--format"
                            && typed_document_subcommand(&routed_args).is_some() =>
                    {
                        routed_args.push(args[index].clone());
                        routed_args.push(normalized);
                    }
                    "ctk3" => {
                        format = Some(RenderFormat::Text);
                        solution_stdout_format = Some(SolutionArtifactOutputFormat::Ctk3);
                    }
                    "fumen" => {
                        format = Some(RenderFormat::Text);
                        solution_stdout_format = Some(SolutionArtifactOutputFormat::Fumen);
                    }
                    _ => {
                        format =
                            Some(RenderFormatSelector::parse(Some(value)).map_err(format_error)?);
                        solution_stdout_format = None;
                    }
                }
                index += 2;
            }
            "--verbose-paths" => {
                verbose_paths = true;
                index += 1;
            }
            "--include-solution-data" => {
                include_solution_data = true;
                index += 1;
            }
            "--ties" => {
                if explicit_ties.requested {
                    return Err(CliParseError::InvalidValue {
                        option: "--ties",
                        value: "specified more than once".to_owned(),
                    });
                }
                explicit_ties.requested = true;
                index += 1;
            }
            "--tie-snapshot" => {
                if explicit_ties.snapshot_path.is_some() {
                    return Err(CliParseError::InvalidValue {
                        option: "--tie-snapshot",
                        value: "specified more than once".to_owned(),
                    });
                }
                let value = option_value(&args, index, "--tie-snapshot")?;
                if value.is_empty() {
                    return Err(CliParseError::InvalidValue {
                        option: "--tie-snapshot",
                        value: value.to_owned(),
                    });
                }
                explicit_ties.snapshot_path = Some(value.to_owned());
                index += 2;
            }
            "--tie-cursor" => {
                if explicit_ties.cursor.is_some() {
                    return Err(CliParseError::InvalidValue {
                        option: "--tie-cursor",
                        value: "specified more than once".to_owned(),
                    });
                }
                let value = option_value(&args, index, "--tie-cursor")?;
                if value.is_empty() {
                    return Err(CliParseError::InvalidValue {
                        option: "--tie-cursor",
                        value: value.to_owned(),
                    });
                }
                explicit_ties.cursor = Some(value.to_owned());
                index += 2;
            }
            "--solution-output" => {
                if solution_output.is_some() {
                    return Err(CliParseError::InvalidValue {
                        option: "--solution-output",
                        value: "specified more than once".to_owned(),
                    });
                }
                let value = option_value(&args, index, "--solution-output")?;
                if value.is_empty() {
                    return Err(CliParseError::InvalidValue {
                        option: "--solution-output",
                        value: value.to_owned(),
                    });
                }
                solution_output = Some(value.to_owned());
                index += 2;
            }
            "--solution-artifact-format" => {
                if solution_artifact_format.is_some() {
                    return Err(CliParseError::InvalidValue {
                        option: "--solution-artifact-format",
                        value: "specified more than once".to_owned(),
                    });
                }
                let value = option_value(&args, index, "--solution-artifact-format")?;
                solution_artifact_format =
                    Some(SolutionArtifactOutputFormat::parse(value).ok_or_else(|| {
                        CliParseError::InvalidValue {
                            option: "--solution-artifact-format",
                            value: value.to_owned(),
                        }
                    })?);
                index += 2;
            }
            "--verbose" => {
                output_verbosity = OutputVerbosity::Verbose;
                index += 1;
            }
            "--diagnostics" => {
                output_verbosity = OutputVerbosity::Diagnostics;
                index += 1;
            }
            "--lang" | "--language" => {
                let value = option_value(&args, index, "--lang")?;
                selected_language =
                    Some(
                        LanguageId::parse(value).ok_or_else(|| CliParseError::InvalidValue {
                            option: "--lang",
                            value: value.to_owned(),
                        })?,
                    );
                index += 2;
            }
            _ => {
                routed_args.push(args[index].clone());
                index += 1;
            }
        }
    }

    let format = format.unwrap_or_default();
    if include_solution_data && format != RenderFormat::Json {
        return Err(CliParseError::InvalidValue {
            option: "--include-solution-data",
            value: "requires --format json".to_owned(),
        });
    }
    if solution_stdout_format.is_some() && include_solution_data {
        return Err(CliParseError::InvalidValue {
            option: "--include-solution-data",
            value: "is incompatible with native document stdout".to_owned(),
        });
    }
    if solution_stdout_format.is_some() && output_verbosity != OutputVerbosity::Default {
        return Err(CliParseError::InvalidValue {
            option: "--format",
            value: "native document stdout does not accept verbose profiles".to_owned(),
        });
    }
    if solution_output.is_none() && solution_artifact_format.is_some() {
        return Err(CliParseError::InvalidValue {
            option: "--solution-artifact-format",
            value: "requires --solution-output".to_owned(),
        });
    }
    if solution_output.is_some() && format == RenderFormat::FumenLike {
        return Err(CliParseError::InvalidValue {
            option: "--solution-output",
            value: "is incompatible with --format fumen-like".to_owned(),
        });
    }
    if solution_stdout_format.is_some() && solution_output.is_some() {
        return Err(CliParseError::InvalidValue {
            option: "--solution-output",
            value: "is incompatible with native document stdout".to_owned(),
        });
    }
    let solution_artifact_output = solution_output.map(|target| {
        SolutionArtifactOutputRequest::new(
            target,
            solution_artifact_format.unwrap_or(SolutionArtifactOutputFormat::Compact),
        )
    });

    Ok((
        format,
        LanguageResolver::resolve_from_selected(selected_language),
        output_verbosity,
        verbose_paths,
        include_solution_data,
        solution_stdout_format,
        solution_artifact_output,
        explicit_ties,
        routed_args,
    ))
}

fn validate_explicit_tie_options(
    command: &ParsedCliCommand,
    options: &ExplicitTieOptions,
) -> Result<(), CliParseError> {
    if !options.active() {
        return Ok(());
    }
    if options.cursor.is_some() {
        if options.requested
            || options.snapshot_path.is_none()
            || !matches!(command, ParsedCliCommand::Continue(args) if args.token().is_none())
        {
            return Err(CliParseError::InvalidValue {
                option: "--tie-cursor",
                value: "requires `clearra continue --tie-snapshot PATH` without a positional continuation token".to_owned(),
            });
        }
        return Ok(());
    }

    if !options.requested {
        return Err(CliParseError::InvalidValue {
            option: "--tie-snapshot",
            value: "requires --ties or --tie-cursor".to_owned(),
        });
    }
    match command {
        ParsedCliCommand::Product(tokens) if is_pc_product(tokens, "minimals") => {
            if options.snapshot_path.is_none() {
                return Err(CliParseError::InvalidValue {
                    option: "--ties",
                    value: "pc minimals requires --tie-snapshot PATH".to_owned(),
                });
            }
            Ok(())
        }
        ParsedCliCommand::Product(tokens) if is_pc_product(tokens, "score-minimals") => {
            if options.snapshot_path.is_none() {
                return Err(CliParseError::InvalidValue {
                    option: "--ties",
                    value: "pc score-minimals requires --tie-snapshot PATH".to_owned(),
                });
            }
            Ok(())
        }
        ParsedCliCommand::Product(tokens) if is_pc_product(tokens, "score") => {
            if options.snapshot_path.is_some() {
                return Err(CliParseError::InvalidValue {
                    option: "--tie-snapshot",
                    value: "pc score is a normal winner family, not a restartable portfolio"
                        .to_owned(),
                });
            }
            Ok(())
        }
        ParsedCliCommand::Product(tokens) if is_pc_product(tokens, "score-finder") => {
            if options.snapshot_path.is_some() {
                return Err(CliParseError::InvalidValue {
                    option: "--tie-snapshot",
                    value: "pc score-finder is a normal winner family, not a restartable portfolio"
                        .to_owned(),
                });
            }
            Ok(())
        }
        ParsedCliCommand::Product(tokens) if is_build_portfolio_product(tokens) => {
            if options.snapshot_path.is_none() {
                return Err(CliParseError::InvalidValue {
                    option: "--ties",
                    value: "Build portfolio requests require --tie-snapshot PATH".to_owned(),
                });
            }
            Ok(())
        }
        ParsedCliCommand::Product(tokens) if is_spin_structure_cover(tokens) => {
            if options.snapshot_path.is_none() {
                return Err(CliParseError::InvalidValue {
                    option: "--ties",
                    value: "spin-structure cover requires --tie-snapshot PATH".to_owned(),
                });
            }
            Ok(())
        }
        _ => Err(CliParseError::InvalidValue {
            option: "--ties",
            value: "is available only for exact PC/Build/spin-structure cover portfolio forms and explicit PC score winner-family views".to_owned(),
        }),
    }
}

fn is_pc_product(tokens: &[String], subcommand: &str) -> bool {
    matches!(
        tokens,
        [binary, command, actual, ..]
            if binary == "clearra" && command == "pc" && actual == subcommand
    )
}

fn is_build_portfolio_product(tokens: &[String]) -> bool {
    matches!(
        tokens,
        [binary, command, subcommand, ..]
            if binary == "clearra"
                && command == "build"
                && matches!(
                    subcommand.as_str(),
                    "cover"
                        | "congruent-cover"
                        | "setup-cover"
                        | "setup-cover-score"
                )
    ) || matches!(
        tokens,
        [binary, command, evaluate, subcommand, ..]
            if binary == "clearra"
                && command == "build"
                && evaluate == "evaluate"
                && matches!(subcommand.as_str(), "minimals" | "score")
    )
}

fn is_spin_structure_cover(tokens: &[String]) -> bool {
    matches!(
        tokens,
        [binary, command, subcommand, ..]
            if binary == "clearra"
                && command == "spin-structure"
                && subcommand == "cover"
    )
}

fn format_error(error: RenderFormatSelectionError) -> CliParseError {
    match error {
        RenderFormatSelectionError::UnsupportedFormat { value } => {
            CliParseError::UnsupportedFormat { value }
        }
    }
}

#[cfg(all(test, not(feature = "gui-only")))]
#[path = "cli_parser_tests.rs"]
mod tests;
