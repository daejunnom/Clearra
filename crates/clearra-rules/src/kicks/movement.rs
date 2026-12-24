//! Board-independent numbering and ordered rotation targets for PC, forward
//! and spin-structure search. Collision and scoring stay with each consumer.
use super::{normalized_kick_delta, KickOffset, KickTableProfile, KickTransition};
use clearra_core_domain::piece::{piece_kind::PieceKind, rotation::RotationState};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct State {
    pub rotation: RotationState,
    pub x: i8,
    pub y: i8,
}

#[inline]
pub fn state_index(width: u8, ceiling: i8, state: State) -> Option<usize> {
    if state.x < 0 || state.x >= width as i8 || state.y < 0 || state.y > ceiling {
        return None;
    }
    Some(
        (state.rotation.quarter_turns() as usize * (ceiling as usize + 1) + state.y as usize)
            * width as usize
            + state.x as usize,
    )
}

#[inline]
pub fn state_from_index(width: u8, ceiling: i8, index: usize) -> State {
    let rotation_stride = (ceiling as usize + 1) * width as usize;
    let rotation = RotationState::from_quarter_turns((index / rotation_stride) as u8)
        .expect("compiled reachability rotation is valid");
    let remainder = index % rotation_stride;
    State {
        rotation,
        x: (remainder % width as usize) as i8,
        y: (remainder / width as usize) as i8,
    }
}

fn rotation_transition_index(from: RotationState, transition_slot: usize) -> usize {
    from.quarter_turns() as usize * 3 + transition_slot
}

pub fn normalized_kick_deltas(
    piece: PieceKind,
    allow_180: bool,
    profile: &KickTableProfile,
) -> [Vec<(i8, i8)>; 12] {
    compile_kicks(piece, allow_180, profile, &mut [&[]; 12])
}

fn compile_kicks<'a>(
    piece: PieceKind,
    allow_180: bool,
    profile: &'a KickTableProfile,
    raw: &mut [&'a [KickOffset]; 12],
) -> [Vec<(i8, i8)>; 12] {
    let mut deltas: [Vec<(i8, i8)>; 12] = std::array::from_fn(|_| Vec::new());
    for from in RotationState::ALL {
        for (slot, to) in [
            from.clockwise(),
            from.counter_clockwise(),
            from.rotated_180(),
        ]
        .into_iter()
        .enumerate()
        {
            if slot == 2 && !allow_180 {
                continue;
            }
            if let Some(sequence) = profile.sequence_for(KickTransition::new(piece, from, to)) {
                let transition = rotation_transition_index(from, slot);
                raw[transition] = sequence.offsets();
                deltas[transition].extend(sequence.offsets().iter().map(|offset| {
                    normalized_kick_delta(piece, from, to, offset.dx(), offset.dy())
                }));
            }
        }
    }
    deltas
}

pub fn source_ceiling(
    height: u8,
    piece: PieceKind,
    allow_180: bool,
    profile: &KickTableProfile,
) -> i8 {
    let maximum_downward = profile
        .entries()
        .iter()
        .filter(|entry| entry.transition().piece() == piece)
        .filter(|entry| allow_180 || !entry.transition().is_180())
        .flat_map(|entry| {
            entry.sequence().offsets().iter().map(move |offset| {
                normalized_kick_delta(
                    piece,
                    entry.transition().from(),
                    entry.transition().to(),
                    offset.dx(),
                    offset.dy(),
                )
                .1
            })
        })
        .filter(|dy| *dy < 0)
        .map(|dy| -dy)
        .max()
        .unwrap_or(0);
    height.saturating_add(maximum_downward as u8) as i8
}

/// Compile the three kick ranges per source. Original kick ranks survive
/// invalid destinations. Each consumer writes its existing evidence layout.
#[inline]
pub fn compile_rotation_ranges(
    width: u8,
    ceiling: i8,
    state_count: usize,
    valid: impl Fn(usize) -> bool,
    kick_deltas: &[&[(i8, i8)]; 12],
    mut emit: impl FnMut(usize, u16, u8),
) -> Vec<u32> {
    let mut offsets = Vec::with_capacity(state_count * 3 + 1);
    let mut count = 0u32;
    offsets.push(0);
    for source in 0..state_count {
        let state = state_from_index(width, ceiling, source);
        for (slot, to) in [
            state.rotation.clockwise(),
            state.rotation.counter_clockwise(),
            state.rotation.rotated_180(),
        ]
        .into_iter()
        .enumerate()
        {
            let transition = rotation_transition_index(state.rotation, slot);
            for (kick_index, &(dx, dy)) in kick_deltas[transition].iter().enumerate() {
                let candidate = State {
                    rotation: to,
                    x: state.x + dx,
                    y: state.y + dy,
                };
                let Some(target) =
                    state_index(width, ceiling, candidate).filter(|&index| valid(index))
                else {
                    continue;
                };
                if let Ok(target) = u16::try_from(target) {
                    count += 1;
                    // Keep the original ordered-table index even when an
                    // earlier offset points outside the valid pose domain.
                    emit(
                        transition,
                        target,
                        u8::try_from(kick_index).unwrap_or(u8::MAX),
                    );
                }
            }
            offsets.push(count);
        }
    }
    offsets
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RotationTarget {
    pub state: u16,
    pub kick_index: u8,
    pub kick_dx: i8,
    pub kick_dy: i8,
}

/// Forward and spin-structure search retain the original kick for replay.
/// PC uses the same range compiler with separate state and rank arrays.
pub struct RotationTargets {
    offsets: Vec<u32>,
    targets: Vec<RotationTarget>,
}

impl RotationTargets {
    pub fn compile(
        width: u8,
        ceiling: i8,
        piece: PieceKind,
        allow_180: bool,
        profile: &KickTableProfile,
        valid: &[bool],
    ) -> Self {
        let mut raw: [&[KickOffset]; 12] = [&[]; 12];
        let deltas = compile_kicks(piece, allow_180, profile, &mut raw);
        let mut targets = Vec::new();
        let offsets = compile_rotation_ranges(
            width,
            ceiling,
            valid.len(),
            |index| valid[index],
            &deltas.each_ref().map(Vec::as_slice),
            |transition, state, kick_index| {
                let offset = raw[transition][usize::from(kick_index)];
                targets.push(RotationTarget {
                    state,
                    kick_index,
                    kick_dx: offset.dx(),
                    kick_dy: offset.dy(),
                });
            },
        );
        Self { offsets, targets }
    }

    #[inline]
    pub fn candidates(&self, source: usize, slot: usize) -> &[RotationTarget] {
        let i = 3 * source + slot;
        &self.targets[self.offsets[i] as usize..self.offsets[i + 1] as usize]
    }
}
