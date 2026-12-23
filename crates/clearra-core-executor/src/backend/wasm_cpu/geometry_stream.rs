//! One compiler, many verification workers. The queue requests another
//! immutable batch only when its previous ready list has been claimed.
use super::*;
use crate::performance::{ExecutorSearchStage, SearchStageSpan};

const BATCH_EXPANSIONS: usize = 65_536;

impl GeometrySearch {
    pub(in super::super) fn next_parallel_batch(
        &mut self,
        catalog: &GeometryCatalog,
        control: &ExecutionControl,
        workers: usize,
    ) -> Result<ParallelGeometryPlan, WasmExactSearchError> {
        self.compile_batch(catalog, control, workers, BATCH_EXPANSIONS)
    }

    pub(in super::super) fn has_pending_compiler(&self) -> bool {
        self.compiler.is_some()
    }

    pub(super) fn compile_batch(
        &mut self,
        catalog: &GeometryCatalog,
        control: &ExecutionControl,
        workers: usize,
        budget: usize,
    ) -> Result<ParallelGeometryPlan, WasmExactSearchError> {
        let compiler = self
            .compiler
            .as_mut()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "geometry_stream_already_exhausted",
            ))?;
        let span = SearchStageSpan::begin(ExecutorSearchStage::WasmParallelStreamCompile);
        let mut next = budget;
        let (family, root, complete) = loop {
            if control.is_cancelled() {
                span.finish(compiler.expanded_nodes as u64);
                return Err(WasmExactSearchError::Cancelled);
            }
            match compiler.advance(catalog) {
                CompileAdvance::Pending => {
                    if compiler.expanded_nodes < next || !compiler.component_entries.is_empty() {
                        continue;
                    }
                    // Product continuations hold live node IDs. Only detach
                    // after all active component plans have closed.
                    let root = compiler.take_completed_siblings()?;
                    // Preserve memo hits across adjacent batches. Periodically
                    // rotate both owners together so snapshot work and storage
                    // cannot grow with the entire input.
                    let rotate = compiler.residual_memo.entry_count as usize
                        >= budget.saturating_mul(3)
                        || compiler.family.node_count() as usize >= budget.saturating_mul(4);
                    if root != FAMILY_INVALID && !rotate {
                        if let Some(family) = compiler.family.traversal_snapshot() {
                            break (family, root, false);
                        }
                    }
                    if rotate || root != FAMILY_INVALID {
                        compiler.residual_memo = ResidualMemo::new(compiler.target_depth);
                        let family =
                            std::mem::replace(&mut compiler.family, GeometrySolutionFamily::new());
                        if root != FAMILY_INVALID {
                            break (family, root, false);
                        }
                    }
                    next = compiler.expanded_nodes.saturating_add(budget);
                }
                CompileAdvance::Complete => {
                    break (
                        std::mem::replace(&mut compiler.family, GeometrySolutionFamily::new()),
                        compiler.root_family,
                        true,
                    );
                }
                CompileAdvance::ResourceIncomplete => {
                    return Err(WasmExactSearchError::InvalidProblem(
                        "geometry_solution_family_storage_unavailable",
                    ))
                }
            }
        };
        let targets = Arc::clone(&compiler.targets);
        let mut counts = None;
        let (mut enumerator, count) = FamilyEnumerator::from_completed_family(
            Arc::clone(&targets),
            family,
            root,
            compiler.target_depth,
            Some(&mut counts),
        );
        enumerator.prefix.mode = self.prefix.mode;
        let mut batch = Self {
            enumerator: Some(enumerator),
            candidate_family_count: count,
            prefix: self.prefix,
            expanded_nodes: std::mem::take(&mut compiler.expanded_nodes),
            peak_frontier: compiler.peak_frontier,
            domain_pruned_states: std::mem::take(&mut compiler.domain_pruned_states),
            hall_pruned_states: std::mem::take(&mut compiler.hall_pruned_states),
            column_pruned_states: std::mem::take(&mut compiler.column_pruned_states),
            component_compositions: std::mem::take(&mut compiler.component_compositions),
            tablebase_pruned_states: std::mem::take(&mut compiler.tablebase_pruned_states),
            ..Self::placeholder()
        };
        if complete {
            self.compiler = None;
        }
        span.finish(batch.expanded_nodes as u64);
        if let Some(counts) = counts {
            match batch.into_parallel_plan(workers, counts) {
                Ok(plan) => return Ok(plan),
                Err(unsplit) => batch = unsplit,
            }
        }
        // A single/empty leaf or unavailable split table still owns its
        // original work. Enumerate it directly without assuming any counts.
        let enumerator = batch
            .enumerator
            .as_mut()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "geometry_stream_enumerator_missing",
            ))?;
        if enumerator.prefix.mode == PhysicalPrefixMode::SkipSubtrees
            && enumerator.prefix_counts.is_none()
        {
            enumerator.prefix.mode = PhysicalPrefixMode::MarkCandidates;
            batch.prefix.mode = enumerator.prefix.mode;
        }
        Ok(ParallelGeometryPlan {
            targets,
            shared_family_bytes: enumerator.family.retained_bytes(),
            group_pattern_index_bytes: 0,
            searches: vec![batch],
            producer: None,
        })
    }
}

impl FamilyCompiler {
    /// Take only finished siblings. The open path, support cursors and used
    /// counts stay in place. A drained residual's remaining tail must never
    /// be cached as the whole suffix for another prefix.
    fn take_completed_siblings(&mut self) -> Result<u32, WasmExactSearchError> {
        let unavailable =
            || WasmExactSearchError::InvalidProblem("geometry_solution_family_storage_unavailable");
        debug_assert!(self.component_entries.is_empty());
        let mut suffix = FAMILY_INVALID;
        for index in (0..self.stack.len()).rev() {
            let frame = self.stack[index];
            debug_assert_eq!(frame.chosen_component_family, FAMILY_INVALID);
            let siblings = self.finalize_union(index).ok_or_else(unavailable)?;
            suffix = self
                .family
                .union(siblings, suffix)
                .ok_or_else(unavailable)?;
            if suffix != FAMILY_INVALID {
                self.stack[index].union_levels.fill(FAMILY_INVALID);
                self.stack[index].complete_residual = false;
                if frame.chosen_row != NO_ROW {
                    suffix = self
                        .family
                        .append(frame.chosen_row, suffix)
                        .ok_or_else(unavailable)?;
                }
            }
        }
        Ok(suffix)
    }
}
