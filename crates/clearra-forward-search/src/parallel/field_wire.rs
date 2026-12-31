//! Field partitions carry a factorized pattern expression once per worker.
//! The task body is a complete first step plus child state (if any), not
//! the lossy compact action used when a parent can reconstruct the board.
use super::*;
use crate::search::discovery::distributed::MAX_RETIRED;
use crate::{ForwardGuarantee, ForwardGuaranteeKind, ForwardPieceSource};
use clearra_core_domain::board::standard_pc_board::Board256Mask;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

pub(super) fn encode_source(output: &mut Vec<u8>, query: &ForwardSearchQuery) {
    let condition = query.guarantee().expect("field query");
    use crate::ForwardSpinLineRequirement as Lines;
    // Unfiltered packets keep their old encoding. Old readers reject
    // the new tags instead of silently dropping a total-line constraint.
    match condition.kind {
        ForwardGuaranteeKind::Build => match query.build_lines() {
            Lines::Any => output.push(0),
            Lines::Exact(n) => output.extend_from_slice(&[3, n]),
            Lines::AtLeast(n) => output.extend_from_slice(&[4, n]),
        },
        ForwardGuaranteeKind::Damage => output.push(1),
        ForwardGuaranteeKind::Spin => output.push(2),
    }
    output.push(u8::from(condition.all_locks));
    match query.piece_source() {
        ForwardPieceSource::FixedQueue(queue) => {
            output.push(0);
            encode_piece_slice(output, queue);
        }
        ForwardPieceSource::Pattern(expr) => {
            output.push(1);
            put_u32(output, expr.pattern_count() as u32);
            put_u32(output, expr.sequence_len() as u32);
            put_u32(output, expr.source().len() as u32);
            output.extend_from_slice(expr.source().as_bytes());
        }
    }
}

pub(super) fn decode_source(
    reader: &mut Reader<'_>,
    c: ForwardSearchConfig,
) -> Result<ForwardSearchQuery, ForwardParallelError> {
    let invalid = ForwardParallelError::InvalidWire("forward_field_source_invalid");
    use crate::ForwardSpinLineRequirement as Lines;
    let mut lines = Lines::Any;
    let kind = match reader.u8()? {
        3 => {
            lines = Lines::Exact(reader.u8()?);
            ForwardGuaranteeKind::Build
        }
        4 => {
            lines = Lines::AtLeast(reader.u8()?);
            ForwardGuaranteeKind::Build
        }
        0 => ForwardGuaranteeKind::Build,
        1 => ForwardGuaranteeKind::Damage,
        2 => ForwardGuaranteeKind::Spin,
        _ => return Err(invalid),
    };
    let all_locks = reader.bool()?;
    let source = if reader.bool()? {
        let count = reader.count()?;
        let visible = reader.count()?;
        let length = reader.collection_count(1)?;
        let source = std::str::from_utf8(reader.take(length)?).map_err(|_| invalid)?;
        let expr = QueuePatternExpression::parse(source, count).map_err(|_| invalid)?;
        if count == 0 || count != expr.pattern_count() || visible > expr.sequence_len() {
            return Err(invalid);
        }
        // Prefix projection keeps all ranks, including hidden multiplicities.
        ForwardPieceSource::Pattern(if visible == expr.sequence_len() {
            expr
        } else {
            expr.prefix(visible)
        })
    } else {
        ForwardPieceSource::FixedQueue(decode_piece_vec(reader)?)
    };
    let query = ForwardSearchQuery::new_with_source(
        Board256Mask::from_words(c.board.words()),
        c.height,
        source,
        c.hold_enabled,
        c.rule_profile,
        c.spin_profile,
        c.initial_combo,
        c.initial_back_to_back,
        c.mode,
    )
    .with_build_lines(lines)
    .with_line_clear_policy(c.line_clear_policy)
    .with_guarantee(ForwardGuarantee { kind, all_locks });
    validate_query(&query)?;
    Ok(query)
}

pub(super) fn encode_root(output: &mut Vec<u8>, task: &FieldTask) {
    output.extend_from_slice(&[task.part, task.parts, task.retired.len() as u8]);
    for &board in &task.retired {
        encode_board(output, board);
    }
    match &task.action {
        ExpandedAction::Child {
            key,
            damage_state,
            step,
        } => {
            output.push(1);
            encode_state(output, *key, *damage_state);
            encode_step(output, step);
        }
        ExpandedAction::DamageTerminal { step, .. } | ExpandedAction::Spin { step, .. } => {
            // The field walk reads the complete event from the step.
            output.push(0);
            encode_step(output, step);
        }
        _ => unreachable!("discovery emits only raw legal locks"),
    }
}

pub(super) fn decode_root(reader: &mut Reader<'_>) -> Result<FieldTask, ForwardParallelError> {
    let part = reader.u8()?;
    let parts = reader.u8()?;
    let count = usize::from(reader.u8()?);
    if count > MAX_RETIRED {
        return Err(ForwardParallelError::InvalidWire(
            "forward_field_retired_count_invalid",
        ));
    }
    let mut retired = Vec::with_capacity(count);
    for _ in 0..count {
        retired.push(decode_board(reader)?);
    }
    let child = reader.bool()?;
    if part >= parts || (!child && parts != 1) {
        return Err(ForwardParallelError::InvalidWire(
            "forward_field_partition_invalid",
        ));
    }
    let action = if child {
        let (key, damage_state) = decode_state(reader)?;
        let step = decode_step(reader)?;
        if key.board.words() != step.board_after()
            || step.total_damage() != damage_state.total_damage()
        {
            return Err(ForwardParallelError::InvalidWire(
                "forward_field_step_mismatch",
            ));
        }
        ExpandedAction::Child {
            key,
            damage_state,
            step,
        }
    } else {
        let step = decode_step(reader)?;
        ExpandedAction::DamageTerminal {
            board: ForwardBoard::from_words(step.board_after()),
            total_damage: step.total_damage(),
            step,
        }
    };
    Ok(FieldTask {
        retired,
        action,
        part,
        parts,
    })
}
