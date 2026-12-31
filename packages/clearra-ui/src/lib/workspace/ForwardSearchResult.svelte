<script lang="ts">
  import { ArrowDownToLine, SearchX } from '@lucide/svelte';
  import { createEventDispatcher, onDestroy } from 'svelte';

  import type {
    ClearraForwardSearchOutcome,
    ClearraSearchProgressTelemetry,
    ClearraWasmSearchReport
  } from '../wasm/wasmCommandClient';
  import { forwardToolLabel, type ForwardDamageAggregation, type ForwardLineFilter, type ForwardTool } from './forwardSearchModel';
  import {
    forwardCommonFieldBoard,
    matchesForwardReport,
    replayForwardPlacementBoard
  } from './forwardPlacementBoard';
  import ResultWorkspaceFrame from './ResultWorkspaceFrame.svelte';
  import SolutionCopyButton from './SolutionCopyButton.svelte';
  import SolutionCopyFormatControl from './SolutionCopyFormatControl.svelte';
  import type {
    SolutionCopyFormat,
    SolutionExportPage
  } from './solutionExport';
  import {
    workspaceMessage,
    type WorkspaceLanguage
  } from './workspaceI18n';
  import type { WorkspaceRuntimeStatus } from './workspaceRuntime';
  import type { WorkspacePublicFailure } from './workspacePublicFailure';

  export let report: ClearraWasmSearchReport | null;
  export let publicFailures: WorkspacePublicFailure[] = [];
  export let status: WorkspaceRuntimeStatus;
  export let elapsedMs = 0;
  export let progressLabel = '';
  export let progressDone = 0;
  export let progressTotal = 0;
  export let progressTelemetry: ClearraSearchProgressTelemetry | null = null;
  export let forwardPatternDone = 0;
  export let forwardPatternTotal = 0;
  export let language: WorkspaceLanguage;
  export let height: number;
  export let initialBoardMask: bigint;
  export let tool: ForwardTool;
  export let damageAggregation: ForwardDamageAggregation = 'maximum';
  export let minimumDamage = 0;
  export let preserveB2B: boolean;
  export let buildLines: ForwardLineFilter = 'any';
  export let representativePerQueue = false;

  const dispatch = createEventDispatcher<{ selectField: bigint }>();
  const RESULT_BATCH_SIZE = 100;

  type PreparedForwardOutcome = {
    outcome: ClearraForwardSearchOutcome;
    board: ReturnType<typeof replayForwardPlacementBoard>;
  };

  let visibleCount = RESULT_BATCH_SIZE;
  let preparedResults: PreparedForwardOutcome[] = [];
  let preparedReport: ClearraWasmSearchReport | null | undefined;
  let preparedOutcomes: ClearraForwardSearchOutcome[] | undefined;
  let preparedTool: ForwardTool | undefined;
  let preparedHeight: number | undefined;
  let preparedInitialBoardMask: bigint | undefined;
  let preparationGeneration = 0;
  let preparationFrame: number | null = null;
  let preparationTimer: ReturnType<typeof setTimeout> | null = null;
  let copyFormat: SolutionCopyFormat = 'ctk';
  $: label = (key: Parameters<typeof workspaceMessage>[1], values: Record<string, string | number> = {}) => workspaceMessage(language, key, values);
  $: matchedReport = matchesForwardReport(tool, report) ? report : null;
  $: guarantee = matchedReport?.forward_guarantee;
  $: outcomes = matchedReport?.forward_outcomes ?? [];
  $: resultInitialBoardMask = parseInitialBoard(report?.forward_initial_board_mask, initialBoardMask);
  $: if (
    report !== preparedReport ||
    outcomes !== preparedOutcomes ||
    tool !== preparedTool ||
    height !== preparedHeight ||
    resultInitialBoardMask !== preparedInitialBoardMask
  ) {
    resetPreparedResults(outcomes, resultInitialBoardMask);
  }
  $: nextRevealCount = Math.min(
    RESULT_BATCH_SIZE,
    Math.max(0, outcomes.length - visibleCount)
  );
  $: nextBatchPrepared = preparedResults.length >= visibleCount + nextRevealCount;
  $: active = status === 'validating' || status === 'running' || status === 'cancelling';
  $: progressDetail = !active || progressTelemetry
    ? ''
    : (progressLabel === 'forward-search'
      ? label('forwardProgressStates', { count: progressDone.toLocaleString(language) })
      : label('forwardProgressStarting'));

  onDestroy(cancelScheduledPreparation);

  function resetPreparedResults(
    nextOutcomes: ClearraForwardSearchOutcome[],
    nextInitialBoardMask: bigint
  ) {
    cancelScheduledPreparation();
    preparationGeneration += 1;
    preparedReport = report;
    preparedOutcomes = nextOutcomes;
    preparedTool = tool;
    preparedHeight = height;
    preparedInitialBoardMask = nextInitialBoardMask;
    visibleCount = Math.min(RESULT_BATCH_SIZE, nextOutcomes.length);
    preparedResults = prepareOutcomeRange(
      nextOutcomes,
      0,
      Math.min(nextOutcomes.length, RESULT_BATCH_SIZE * 2),
      nextInitialBoardMask,
      height
    );
  }

  function outcomeBoard(
    boardMask: bigint,
    boardHeight: number,
    outcome: ClearraForwardSearchOutcome
  ) {
    return tool === 'build-100'
      ? forwardCommonFieldBoard(outcome)
      : replayForwardPlacementBoard(boardMask, boardHeight, outcome.path);
  }

  function prepareOutcomeRange(
    source: ClearraForwardSearchOutcome[],
    start: number,
    end: number,
    boardMask: bigint,
    boardHeight: number
  ): PreparedForwardOutcome[] {
    return source.slice(start, end).map((outcome) => ({
      outcome,
      board: outcomeBoard(boardMask, boardHeight, outcome)
    }));
  }

  function showMore() {
    const nextVisibleCount = Math.min(
      outcomes.length,
      visibleCount + RESULT_BATCH_SIZE
    );
    if (preparedResults.length < nextVisibleCount) return;
    visibleCount = nextVisibleCount;
    scheduleNextPreparation();
  }

  function scheduleNextPreparation() {
    cancelScheduledPreparation();
    const targetCount = Math.min(
      outcomes.length,
      visibleCount + RESULT_BATCH_SIZE
    );
    if (preparedResults.length >= targetCount) return;

    const generation = preparationGeneration;
    const source = outcomes;
    const boardMask = resultInitialBoardMask;
    const boardHeight = height;
    const prepare = () => {
      preparationTimer = null;
      if (
        generation !== preparationGeneration ||
        source !== outcomes ||
        boardMask !== resultInitialBoardMask ||
        boardHeight !== height
      ) {
        return;
      }
      const start = preparedResults.length;
      if (start >= targetCount) return;
      preparedResults = [
        ...preparedResults,
        ...prepareOutcomeRange(source, start, targetCount, boardMask, boardHeight)
      ];
    };

    if (typeof requestAnimationFrame === 'function') {
      preparationFrame = requestAnimationFrame(() => {
        preparationFrame = null;
        preparationTimer = setTimeout(prepare, 0);
      });
    } else {
      preparationTimer = setTimeout(prepare, 0);
    }
  }

  function cancelScheduledPreparation() {
    if (preparationFrame !== null) {
      cancelAnimationFrame(preparationFrame);
      preparationFrame = null;
    }
    if (preparationTimer !== null) {
      clearTimeout(preparationTimer);
      preparationTimer = null;
    }
  }

  function groupLabel(outcome: ClearraForwardSearchOutcome): string {
    if (outcome.group === 't') return 'T';
    if (outcome.group === 'other') return label('nonTPieces');
    if (outcome.group === 'integrated') return label('integratedSpins');
    return '';
  }

  function evidencePathCount(outcome: ClearraForwardSearchOutcome): string {
    try {
      return BigInt(outcome.evidence_path_count).toLocaleString(language);
    } catch {
      return outcome.evidence_path_count;
    }
  }

  function parseInitialBoard(value: string | null | undefined, fallback: bigint): bigint {
    try {
      return value ? BigInt(value) : fallback;
    } catch {
      return fallback;
    }
  }

  async function loadAllOutcomePages(
    signal?: AbortSignal
  ): Promise<SolutionExportPage[]> {
    const pages: SolutionExportPage[] = [];
    for (let offset = 0; offset < outcomes.length; offset += RESULT_BATCH_SIZE) {
      throwIfAborted(signal);
      const end = Math.min(outcomes.length, offset + RESULT_BATCH_SIZE);
      for (let index = offset; index < end; index += 1) {
        const board = outcomeBoard(resultInitialBoardMask, height, outcomes[index]);
        if (board) pages.push(board.page);
      }
      if (end < outcomes.length) await nextPaint();
    }
    throwIfAborted(signal);
    return pages;
  }

  function nextPaint(): Promise<void> {
    return new Promise((resolve) => requestAnimationFrame(() => resolve()));
  }

  function throwIfAborted(signal: AbortSignal | undefined) {
    if (!signal?.aborted) return;
    if (signal.reason instanceof Error) throw signal.reason;
    const error = new Error('Solution copy was aborted.');
    error.name = 'AbortError';
    throw error;
  }
</script>

<ResultWorkspaceFrame
  ariaLabel={label('results')}
  {status}
  statusLabel={label(status)}
  elapsedLabel={label('elapsed')}
  elapsedText={`${(elapsedMs / 1000).toFixed(1)}s`}
  progressProfile={tool === 'build-100' ? 'build' : tool === 'spin-finder' ? 'spin' : tool}
  progressMode={tool === 'build-100'
    ? 'buildability'
    : tool === 'damage'
      ? (damageAggregation === 'at-least' ? 'damage-at-least' : 'damage-maximum')
      : tool === 'spin-finder' ? 'spin' : 'ren'}
  {language}
  {progressLabel}
  {progressDetail}
  {progressDone}
  {progressTotal}
  {progressTelemetry}
  {forwardPatternDone}
  {forwardPatternTotal}
  {publicFailures}
>
  {#if !active && status !== 'failed' && status !== 'terminated'}
    {#if !matchedReport}
      <div class="empty"><SearchX size={20} strokeWidth={1.7} /><p>{label('noForwardResult')}</p></div>
    {:else}
      <header class="result-header">
      <h2>{label(forwardToolLabel[tool])}</h2>
      <dl>
        {#if tool !== 'ren'}
          <div><dt>{label('preserveB2B')}</dt><dd>{label(preserveB2B ? 'enabled' : 'disabled')}</dd></div>
        {/if}
        {#if guarantee}
          {#if tool === 'build-100' && buildLines !== 'any'}
            <div><dt>{label('spinLines')}</dt><dd>{buildLines.endsWith('+') ? buildLines.slice(0, -1) + ' ' + label('orMoreLines') : buildLines}</dd></div>
          {/if}
          <div><dt>{label('forwardPatterns')}</dt><dd>{guarantee.total_patterns.toLocaleString(language)}</dd></div>
          <div><dt>{label('forwardCommonFields')}</dt><dd>{guarantee.covered_fields.toLocaleString(language)}</dd></div>
        {:else if tool === 'damage'}
          <div><dt>{label('maximumDamage')}</dt><dd>{matchedReport.maximum_damage ?? '-'}</dd></div>
          {#if damageAggregation === 'at-least'}<div><dt>{label('minimumDamage')}</dt><dd>{minimumDamage}</dd></div>{/if}
        {:else if tool === 'ren'}
          <div><dt>{label('maximumRen')}</dt><dd>{matchedReport.maximum_ren ?? '-'}</dd></div>
        {/if}
        {#if !guarantee}<div><dt>{label(tool === 'damage' ? (damageAggregation === 'maximum' ? 'bestRoutes' : 'matchingDamageRoutes') : tool === 'spin-finder' ? 'spinResults' : 'renResults')}</dt><dd>{outcomes.length.toLocaleString(language)}</dd></div>{/if}
      </dl>
      </header>
      {#if !guarantee && representativePerQueue}
        <p class="guarantee-summary">{label('forwardRepresentative')}</p>
      {/if}
      <div class="copy-format-row">
        <SolutionCopyFormatControl
          bind:value={copyFormat}
          {language}
          loadPages={outcomes.length ? loadAllOutcomePages : null}
        />
      </div>

      {#if outcomes.length === 0}
        <div class="empty"><SearchX size={20} strokeWidth={1.7} /><p>{label(guarantee ? 'forwardNoCommon' : 'noForwardSolutions')}</p></div>
      {:else}
        <div class="outcome-grid">
          {#each preparedResults.slice(0, visibleCount) as result, index}
            <article class:selectable={!!guarantee && !!result.board}>
              <div class="card-heading">
                <strong>{guarantee ? label('forwardField', { number: index + 1 }) : tool === 'damage' ? label('damageRoute', { number: index + 1 }) : tool === 'spin-finder' ? label('spinResult', { number: index + 1 }) : label('renResult', { number: index + 1 })}</strong>
                <div class="card-actions">
                  {#if guarantee}<b>100%</b>{:else if tool === 'damage'}<b>{result.outcome.total_damage} {label('damage')}</b>{:else if tool === 'spin-finder'}<b>{groupLabel(result.outcome)} · {result.outcome.spin_lines}L{result.outcome.spin_mini ? ` · ${label('mini')}` : ''}</b>{:else}<b>{result.outcome.ren_count ?? 0} REN</b>{/if}
                  <SolutionCopyButton
                    page={result.board?.page ?? null}
                    format={copyFormat}
                    {language}
                  />
                </div>
              </div>
              <p class="source-queue">{label(guarantee ? 'forwardWitness' : 'sourceQueue')} · <b>{result.outcome.source_queue}</b></p>
              {#if tool === 'spin-finder' && result.outcome.evidence_complete && result.outcome.evidence_path_count !== '1'}
                <p class="evidence-count">{label('foldedEvidencePaths', { count: evidencePathCount(result.outcome) })}</p>
              {/if}
              {#if result.board}
                <div class="board" style={`--rows:${result.board.height};aspect-ratio:${10 / result.board.height}`} aria-label={label(guarantee ? 'forwardFinalBoard' : 'minoPlacement')}>
                  {#each result.board.cells as cell}
                    <i class:empty={cell === null} class:existing={cell === 'G'} class={`piece-${cell ?? 'empty'}`}></i>
                  {/each}
                </div>
              {/if}
              {#if guarantee && result.board}
                {@const finalMask = result.board.page.initialMask}
                <button
                  type="button"
                  class="select-field"
                  aria-label={label('forwardSelectField', { number: index + 1 })}
                  on:click={() => dispatch('selectField', finalMask)}
                >
                  <ArrowDownToLine size={15} strokeWidth={1.8} />{label('useAsNextBase')}
                </button>
              {:else if !guarantee}
                <ol>
                  {#each result.outcome.path as step}
                    <li><span>{step.piece} · R{step.rotation} · ({step.x}, {step.y})</span><em>{step.cleared_lines}L{step.spin_piece ? ` · ${step.spin_piece}${step.spin_mini ? ' mini' : ''}` : ''}{tool === 'damage' ? ` · +${step.damage}` : ''}</em></li>
                  {/each}
                </ol>
              {/if}
            </article>
          {/each}
        </div>
        {#if visibleCount < outcomes.length}
          <button
            class="more"
            type="button"
            disabled={!nextBatchPrepared}
            aria-busy={!nextBatchPrepared}
            on:click={showMore}
          >{label('showMore', { count: nextRevealCount })}</button>
        {/if}
      {/if}
    {/if}
  {/if}
</ResultWorkspaceFrame>

<style>
  .result-header { align-items: end; border-bottom: 1px solid #dce2de; display: flex; gap: 24px; justify-content: space-between; padding-bottom: 18px; }
  .result-header h2 { color: #17211e; font-size: 15px; margin: 0; }
  dt { color: #697570; font-size: 10px; }
  .copy-format-row { margin-top: 16px; }
  dl { display: flex; flex-wrap: wrap; gap: 16px; margin: 0; }
  dl div { display: grid; gap: 3px; text-align: right; }
  dd { color: #123f3a; font-size: 17px; font-weight: 800; margin: 0; }
  .outcome-grid { display: grid; gap: 14px; grid-template-columns: repeat(auto-fill, minmax(270px, 1fr)); margin-top: 20px; }
  article { border: 1px solid #d3dbd6; border-radius: 6px; min-width: 0; padding: 14px; }
  article.selectable { isolation: isolate; position: relative; }
  .select-field { align-items: center; background: #fff; border: 1px solid #aebbb5; border-radius: 5px; color: #27403a; cursor: pointer; display: inline-flex; font-size: 11px; font-weight: 700; gap: 7px; justify-content: center; margin-top: 10px; min-height: 34px; padding: 7px 10px; position: static; width: 100%; }
  .select-field::after { border-radius: 6px; content: ''; inset: 0; position: absolute; }
  .select-field:hover::after, .select-field:focus-visible::after { outline: 2px solid #086c64; }
  .selectable .card-actions :global(button) { position: relative; z-index: 1; }
  .card-heading { align-items: center; display: flex; font-size: 11px; gap: 12px; justify-content: space-between; margin-bottom: 10px; }
  .card-heading b { color: #086c64; }
  .card-actions { align-items: center; display: flex; gap: 6px; }
  .source-queue { color: #697570; font: 10px ui-monospace, SFMono-Regular, Consolas, monospace; margin: -4px 0 9px; }
  .source-queue b { color: #23433e; overflow-wrap: anywhere; }
  .guarantee-summary { font-size: 12px; color: #52645e; }
  .evidence-count { color: #52645e; font-size: 10px; margin: -3px 0 9px; }
  .board { background: #111918; display: grid; gap: 0; grid-template-columns: repeat(10, minmax(0, 1fr)); grid-template-rows: repeat(var(--rows), minmax(0, 1fr)); margin: 0 auto; overflow: hidden; width: min(100%, 230px); }
  .board i { background: var(--cell-color); box-shadow: 0 0 0 .5px var(--cell-color); min-height: 0; min-width: 0; }
  .board i.empty { --cell-color: #1d2927; box-shadow: inset 0 0 0 1px rgba(216,226,222,.16); }
  .board i.existing { --cell-color: #78817e; }
  .piece-I { --cell-color: #60d6db; }
  .piece-O { --cell-color: #f2cb52; }
  .piece-T { --cell-color: #c47bdc; }
  .piece-S { --cell-color: #70c982; }
  .piece-Z { --cell-color: #ec7771; }
  .piece-J { --cell-color: #6d91e5; }
  .piece-L { --cell-color: #eaa05d; }
  ol { display: grid; gap: 4px; list-style: none; margin: 12px 0 0; max-height: 122px; overflow: auto; padding: 0; }
  li { align-items: center; background: #f1f4f2; color: #34423e; display: flex; font-size: 10px; gap: 8px; justify-content: space-between; padding: 6px 7px; }
  li em { color: #60706a; font-style: normal; text-align: right; }
  .empty { align-items: center; color: #77827d; display: flex; gap: 9px; justify-content: center; min-height: 130px; }
  .empty p { margin: 0; }
  .more { background: #fff; border: 1px solid #aebbb5; border-radius: 5px; color: #23433e; cursor: pointer; display: block; font-size: 11px; font-weight: 750; margin: 18px auto 0; min-height: 34px; padding: 0 14px; }
  .more:disabled { cursor: wait; opacity: .6; }
  @media (max-width: 720px) { .result-header { align-items: stretch; flex-direction: column; } dl { justify-content: space-between; } }
</style>
