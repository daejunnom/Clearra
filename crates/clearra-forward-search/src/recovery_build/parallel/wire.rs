//! Versioned value-only packets. Every packet binds the exact query bytes, not
//! a probabilistic hash. The outer runtime separately owns job/generation IDs.
use super::super::{RecoveryBuildFields, RecoveryBuildStep};
use super::*;
use crate::CrossStageEarlyLimit;
use clearra_core_domain::{board::standard_pc_board::Board256Mask, piece::piece_kind::PieceKind};
use clearra_rules::profile::rule_profile::RuleProfileId;
use clearra_scoring::profile::SpinProfileId;
// Both range and catalog packets bind the complete initialization bytes.
// V6 excludes peers that still expand reflections using the board alone.
pub(super) const INIT: &[u8] = b"RBIN\x06";
const TASK: &[u8] = b"RBTK\x05";
const RESULT: &[u8] = b"RBRS\x05";
type Error = RecoveryBuildParallelError;
fn bad() -> Error {
    Error::InvalidWire("invalid recovery-build packet")
}
#[derive(Default)]
pub(in crate::recovery_build) struct Writer(pub(in crate::recovery_build) Vec<u8>);
impl Writer {
    pub(in crate::recovery_build) fn byte(&mut self, value: u8) {
        self.0.push(value);
    }
    pub(in crate::recovery_build) fn flag(&mut self, value: bool) {
        self.byte(u8::from(value));
    }
    pub(in crate::recovery_build) fn number(&mut self, value: u128) {
        self.0.extend(value.to_le_bytes());
    }
    pub(in crate::recovery_build) fn bytes(&mut self, bytes: &[u8]) {
        self.number(bytes.len() as u128);
        self.0.extend(bytes);
    }
    pub(in crate::recovery_build) fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }
    pub(in crate::recovery_build) fn words(&mut self, words: [u64; 4]) {
        for word in words {
            self.0.extend(word.to_le_bytes());
        }
    }
}
pub(in crate::recovery_build) struct Reader<'a>(pub(in crate::recovery_build) &'a [u8]);
impl<'a> Reader<'a> {
    pub(in crate::recovery_build) fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let bytes = self.0.get(..len).ok_or_else(bad)?;
        self.0 = &self.0[len..];
        Ok(bytes)
    }
    pub(in crate::recovery_build) fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    pub(in crate::recovery_build) fn flag(&mut self) -> Result<bool, Error> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(bad()),
        }
    }
    pub(in crate::recovery_build) fn number(&mut self) -> Result<u128, Error> {
        Ok(u128::from_le_bytes(
            self.take(16)?.try_into().map_err(|_| bad())?,
        ))
    }
    pub(in crate::recovery_build) fn count(&mut self, max: usize) -> Result<usize, Error> {
        let n = usize::try_from(self.number()?).map_err(|_| bad())?;
        if n > max {
            Err(bad())
        } else {
            Ok(n)
        }
    }
    pub(in crate::recovery_build) fn bytes(&mut self) -> Result<&'a [u8], Error> {
        let n = self.count(self.0.len())?;
        self.take(n)
    }
    pub(in crate::recovery_build) fn text(&mut self) -> Result<&'a str, Error> {
        std::str::from_utf8(self.bytes()?).map_err(|_| bad())
    }
    pub(in crate::recovery_build) fn words(&mut self) -> Result<[u64; 4], Error> {
        let mut result = [0; 4];
        for word in &mut result {
            *word = u64::from_le_bytes(self.take(8)?.try_into().map_err(|_| bad())?);
        }
        Ok(result)
    }
    pub(in crate::recovery_build) fn header(&mut self, magic: &[u8]) -> Result<(), Error> {
        if self.take(magic.len())? != magic {
            Err(bad())
        } else {
            Ok(())
        }
    }
    pub(in crate::recovery_build) fn end(self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(bad())
        }
    }
}
pub(super) fn encode_initialization(q: &RecoveryBuildQuery) -> Vec<u8> {
    let mut w = Writer(INIT.to_vec());
    w.byte(q.fields.height);
    w.words(q.fields.initial.words());
    w.words(q.fields.middle.words());
    w.words(q.fields.result.words());
    w.text(&q.first_supply);
    w.text(&q.second_supply);
    w.number(q.chain_stages.len() as u128);
    for stage in &q.chain_stages {
        w.words(stage.target.words());
        w.text(&stage.supply);
    }
    w.flag(matches!(q.early_limit, CrossStageEarlyLimit::Auto));
    w.number(match q.early_limit {
        CrossStageEarlyLimit::Auto => 0,
        CrossStageEarlyLimit::AtMost(n) => n as u128,
    });
    w.flag(q.all_solutions);
    w.flag(q.minimum_solutions);
    w.number(q.required_solution_keys.len() as u128);
    for key in &q.required_solution_keys {
        w.text(key);
    }
    w.flag(q.minimum_source_identity.is_some());
    if let Some(id) = &q.minimum_source_identity {
        w.text(id);
    }
    w.flag(q.allow_piece_exchange);
    w.flag(q.hold_enabled);
    w.flag(q.preserve_b2b);
    w.flag(q.initial_b2b);
    w.text(q.rule_profile.as_str());
    w.text(q.spin_profile.as_str());
    w.0
}
pub(super) fn decode_initialization(bytes: &[u8]) -> Result<RecoveryBuildQuery, Error> {
    let mut r = Reader(bytes);
    r.header(INIT)?;
    let fields = RecoveryBuildFields {
        height: r.byte()?,
        initial: Board256Mask::from_words(r.words()?),
        middle: Board256Mask::from_words(r.words()?),
        result: Board256Mask::from_words(r.words()?),
    };
    let first_supply = r.text()?.to_owned();
    let second_supply = r.text()?.to_owned();
    let n = r.count(60)?;
    let mut chain_stages = Vec::with_capacity(n);
    for _ in 0..n {
        chain_stages.push(super::super::chain::RecoveryChainStage {
            target: Board256Mask::from_words(r.words()?),
            supply: r.text()?.to_owned(),
        });
    }
    let auto = r.flag()?;
    let early = r.count(usize::MAX)?;
    if auto && early != 0 {
        return Err(bad());
    }
    let q = RecoveryBuildQuery {
        chain_stages,
        fields,
        first_supply,
        second_supply,
        early_limit: if auto {
            CrossStageEarlyLimit::Auto
        } else {
            CrossStageEarlyLimit::AtMost(early)
        },
        all_solutions: r.flag()?,
        minimum_solutions: r.flag()?,
        required_solution_keys: {
            let count = r.count(r.0.len() / 16)?;
            let mut keys = Vec::new();
            keys.try_reserve(count).map_err(|_| bad())?;
            for _ in 0..count {
                keys.push(r.text()?.to_owned());
            }
            keys
        },
        minimum_source_identity: if r.flag()? {
            Some(r.text()?.to_owned())
        } else {
            None
        },
        allow_piece_exchange: r.flag()?,
        hold_enabled: r.flag()?,
        preserve_b2b: r.flag()?,
        initial_b2b: r.flag()?,
        rule_profile: RuleProfileId::parse(r.text()?).ok_or_else(bad)?,
        spin_profile: SpinProfileId::parse(r.text()?).ok_or_else(bad)?,
    };
    r.end()?;
    q.validate()?;
    Ok(q)
}
fn task_write(w: &mut Writer, init: &[u8], task: Task) {
    w.bytes(init);
    w.number(task.start);
    w.byte(task.count as u8);
    w.byte(task.examples);
}
fn task_read(r: &mut Reader<'_>, init: &[u8]) -> Result<Task, Error> {
    if r.bytes()? != init {
        return Err(Error::InvalidWire("recovery query binding mismatch"));
    }
    let task = Task {
        start: r.number()?,
        count: usize::from(r.byte()?),
        examples: r.byte()?,
    };
    if task.count == 0 || task.count > MAX_BATCH || task.examples > 3 {
        return Err(bad());
    }
    Ok(task)
}
pub(super) fn encode_task(init: &[u8], task: Task) -> Vec<u8> {
    let mut w = Writer(TASK.to_vec());
    task_write(&mut w, init, task);
    w.0
}
pub(super) fn decode_task(bytes: &[u8], init: &[u8]) -> Result<Task, Error> {
    let mut r = Reader(bytes);
    r.header(TASK)?;
    let task = task_read(&mut r, init)?;
    r.end()?;
    Ok(task)
}
fn status_code(status: RecoveryBuildStatus) -> u8 {
    match status {
        RecoveryBuildStatus::Normal => 0,
        RecoveryBuildStatus::Recovery => 1,
        RecoveryBuildStatus::NoPath => 2,
    }
}
fn status(r: &mut Reader<'_>) -> Result<RecoveryBuildStatus, Error> {
    match r.byte()? {
        0 => Ok(RecoveryBuildStatus::Normal),
        1 => Ok(RecoveryBuildStatus::Recovery),
        2 => Ok(RecoveryBuildStatus::NoPath),
        _ => Err(bad()),
    }
}
pub(in crate::recovery_build) fn write_path(w: &mut Writer, p: &RecoveryBuildFixedReport) {
    w.byte(status_code(p.status));
    w.number(p.states as u128);
    w.number(p.effective_max_early as u128);
    w.number(p.actual_early as u128);
    for value in p.exchange_balance {
        w.0.extend(value.to_le_bytes());
    }
    w.words(p.terminal_board);
    w.words(p.result_target);
    w.words(p.middle_target);
    w.number(p.stage_targets.len() as u128);
    for target in &p.stage_targets {
        w.words(*target);
    }
    w.number(p.stage_source_lengths.len() as u128);
    for len in &p.stage_source_lengths {
        w.number(u128::from(*len));
    }
    w.number(p.stage_early_counts.len() as u128);
    for early in &p.stage_early_counts {
        w.byte(*early);
    }
    w.number(p.steps.len() as u128);
    for s in &p.steps {
        w.number(s.source_index as u128);
        w.flag(s.result_target);
        w.byte(s.piece.as_ascii() as u8);
        w.byte(s.rotation);
        w.byte(s.x as u8);
        w.byte(s.y as u8);
        w.text(s.hold_decision);
        w.words(s.board_before);
        w.words(s.placement);
        w.words(s.board_after);
        w.0.extend(s.cleared_rows.to_le_bytes());
        w.byte(s.cleared_lines);
        w.flag(s.recognized_spin);
        w.flag(s.b2b_active);
        w.flag(s.middle_complete);
        w.number(s.logical_cells.len() as u128);
        for cell in &s.logical_cells {
            w.0.extend(cell.to_le_bytes());
        }
    }
}
pub(in crate::recovery_build) fn read_path(
    r: &mut Reader<'_>,
) -> Result<RecoveryBuildFixedReport, Error> {
    let status = status(r)?;
    let states = r.count(usize::MAX)?;
    let effective_max_early = r.count(usize::MAX)?;
    let actual_early = r.count(effective_max_early)?;
    let mut exchange_balance = [0_i16; 7];
    for value in &mut exchange_balance {
        *value = i16::from_le_bytes(r.take(2)?.try_into().map_err(|_| bad())?);
    }
    let terminal_board = r.words()?;
    let result_target = r.words()?;
    let middle_target = r.words()?;
    let n = r.count(60)?;
    let mut stage_targets = Vec::with_capacity(n);
    for _ in 0..n {
        stage_targets.push(r.words()?);
    }
    let n = r.count(60)?;
    let mut stage_source_lengths = Vec::with_capacity(n);
    for _ in 0..n {
        stage_source_lengths.push(u16::try_from(r.number()?).map_err(|_| bad())?);
    }
    let n = r.count(59)?;
    let mut stage_early_counts = Vec::with_capacity(n);
    for _ in 0..n {
        stage_early_counts.push(r.byte()?);
    }
    let count = r.count(120)?;
    let mut steps = Vec::with_capacity(count);
    for _ in 0..count {
        let source_index = r.count(usize::MAX)?;
        let result_target = r.flag()?;
        let piece = match r.byte()? {
            b'I' => PieceKind::I,
            b'J' => PieceKind::J,
            b'L' => PieceKind::L,
            b'O' => PieceKind::O,
            b'S' => PieceKind::S,
            b'T' => PieceKind::T,
            b'Z' => PieceKind::Z,
            _ => return Err(bad()),
        };
        let rotation = r.byte()?;
        let x = r.byte()? as i8;
        let y = r.byte()? as i8;
        if rotation > 3 {
            return Err(bad());
        }
        let hold_decision = match r.text()? {
            "none" => "none",
            "swap" => "swap",
            "store" => "store",
            // The exact serial search can consume the last held token after
            // exhausting the input. Preserve that action across worker wires.
            "release-held-at-terminal" => "release-held-at-terminal",
            _ => return Err(bad()),
        };
        let board_before = r.words()?;
        let placement = r.words()?;
        let board_after = r.words()?;
        let cleared_rows = u32::from_le_bytes(r.take(4)?.try_into().map_err(|_| bad())?);
        let cleared_lines = r.byte()?;
        let recognized_spin = r.flag()?;
        let b2b_active = r.flag()?;
        let middle_complete = r.flag()?;
        let n = r.count(48)?;
        let mut logical_cells = Vec::with_capacity(n);
        for _ in 0..n {
            logical_cells.push(u16::from_le_bytes(
                r.take(2)?.try_into().map_err(|_| bad())?,
            ));
        }
        steps.push(RecoveryBuildStep {
            source_index,
            result_target,
            piece,
            rotation,
            x,
            y,
            hold_decision,
            board_before,
            placement,
            board_after,
            cleared_rows,
            cleared_lines,
            recognized_spin,
            b2b_active,
            middle_complete,
            logical_cells,
        });
    }
    Ok(RecoveryBuildFixedReport {
        middle_target,
        stage_targets,
        stage_source_lengths,
        stage_early_counts,
        status,
        states,
        effective_max_early,
        actual_early,
        exchange_balance,
        steps,
        terminal_board,
        result_target,
    })
}
pub(super) fn encode_result(init: &[u8], batch: &ResultBatch) -> Vec<u8> {
    let mut w = Writer(RESULT.to_vec());
    task_write(&mut w, init, batch.task);
    for count in batch.block.counts {
        w.number(count);
    }
    for probability in batch.block.probabilities {
        w.0.extend(probability.to_le_bytes());
    }
    w.number(batch.block.states);
    for example in [&batch.block.normal, &batch.block.recovery] {
        w.flag(example.is_some());
        if let Some(example) = example {
            w.number(example.first_pattern as u128);
            w.number(example.second_pattern as u128);
            write_path(&mut w, &example.path);
        }
    }
    w.0
}
pub(super) fn decode_result(bytes: &[u8], init: &[u8]) -> Result<ResultBatch, Error> {
    let mut r = Reader(bytes);
    r.header(RESULT)?;
    let task = task_read(&mut r, init)?;
    let mut counts = [0; 3];
    for count in &mut counts {
        *count = r.number()?;
    }
    let mut probabilities = [0.0; 3];
    for p in &mut probabilities {
        *p = f64::from_le_bytes(r.take(8)?.try_into().map_err(|_| bad())?);
        if !p.is_finite() || !(0.0..=1.0).contains(p) {
            return Err(bad());
        }
    }
    let states = r.number()?;
    let mut examples = [None, None];
    for example in &mut examples {
        if r.flag()? {
            *example = Some(RecoveryBuildExample {
                first_pattern: r.count(usize::MAX)?,
                second_pattern: r.count(usize::MAX)?,
                first_queue: Vec::new(),
                second_queue: Vec::new(),
                path: read_path(&mut r)?,
            });
        }
    }
    r.end()?;
    let [normal, recovery] = examples;
    Ok(ResultBatch {
        task,
        block: BlockResult {
            counts,
            probabilities,
            states,
            normal,
            recovery,
        },
    })
}
