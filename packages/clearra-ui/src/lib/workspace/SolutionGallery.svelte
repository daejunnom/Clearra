<script lang="ts">
  import { AlertTriangle } from '@lucide/svelte';
  import { createEventDispatcher, onDestroy, tick } from 'svelte';
  import { componentMessage } from '../i18n/componentCatalog';

  import SolutionBoardPreview from './SolutionBoardPreview.svelte';
  import SolutionCopyButton from './SolutionCopyButton.svelte';
  import {
    formatFinesseInputCount,
    representativeWitnessExportForSolution,
    type BuildProbabilitySolutionFinesse
  } from './buildProbabilityFinesse';
  import {
    type SolutionCopyFormat,
    type SolutionExportPage
  } from './solutionExport';
  import {
    solutionBoardPreviewFromKey,
    type SolutionBoardPreviewView
  } from './solutionBoardPreview';
  import type { ClearraFinesseRepresentativeWitness } from '../wasm/wasmCommandClient';
  import {
    solutionPageResultIdentity,
    type SolutionPageLoader
  } from './solutionPageSource';
  import { workspaceMessage, workspaceNumberFormats, type WorkspaceLanguage } from './workspaceI18n';

  export let solutionKeys: string[] = [];
  export let solutionCount = solutionKeys.length;
  export let loadSolutionPage: SolutionPageLoader | null = null;
  export let solutionProbabilities: Record<
    string,
    {
      probability: string;
      probability_complete: boolean;
    }
  > = {};
  export let solutionAverageScores: Record<
    string,
    {
      average_score: string;
      score_complete: boolean;
    }
  > = {};
  export let solutionFinesse: Record<string, BuildProbabilitySolutionFinesse[]> = {};
  export let representativeWitness: ClearraFinesseRepresentativeWitness | null = null;
  export let commentForKey: ((key: string) => string | undefined) | undefined = undefined;
  export let solutionCaptions: string[] = [];
  export let solutionSetHash = '';
  export let solutionOrdinalBase = '0';
  export let targetLines = 4;
  export let language: WorkspaceLanguage;
  export let copyFormat: SolutionCopyFormat = 'ctk';
  export let allowMandatorySelection = false;
  export let mandatorySolutionKeys: string[] = [];

  const dispatch = createEventDispatcher<{ toggleMandatory: string }>();

  const PAGE_SIZE = 100;

  type SolutionView = SolutionBoardPreviewView;

  type PreparedSolution = SolutionView & {
    index: number;
    key: string;
  };

  let visibleCount = PAGE_SIZE;
  let preparedCount = PAGE_SIZE * 2;
  let preparedSolutions: PreparedSolution[] = [];
  let lastSetIdentity = '';
  let solutionViewCache = new Map<string, SolutionView>();
  let loadedSolutionKeys: string[] = [];
  let loadingMore = false;
  let pageTotal = solutionCount;
  let pageLoadFailed = false;
  let pageLoadController: AbortController | null = null;

  onDestroy(() => abortPageLoads('Solution gallery was disposed.'));

  $: label = (
    key: Parameters<typeof workspaceMessage>[1],
    values: Record<string, string | number> = {}
  ) => workspaceMessage(language, key, values);
  $: setIdentity = `${solutionPageResultIdentity(
    solutionSetHash,
    solutionCount,
    solutionKeys
  )}:ordinal-base:${solutionOrdinalBase}:lines:${targetLines}`;
  $: if (setIdentity !== lastSetIdentity) {
    abortPageLoads('Solution gallery result was replaced.');
    pageLoadController = new AbortController();
    lastSetIdentity = setIdentity;
    visibleCount = PAGE_SIZE;
    loadedSolutionKeys = solutionKeys.length <= solutionCount ? solutionKeys : solutionKeys.slice(0, solutionCount);
    pageTotal = solutionCount;
    pageLoadFailed = false;
    loadingMore = false;
    preparedCount = Math.min(loadedSolutionKeys.length, PAGE_SIZE * 2);
    solutionViewCache = new Map<string, SolutionView>();
    if (loadedSolutionKeys.length === 0 && solutionCount > 0 && loadSolutionPage) {
      void primeInitialPage(setIdentity, pageLoadController);
    }
  }
  $: totalSolutionCount = Math.max(solutionCount, pageTotal, loadedSolutionKeys.length);
  $: minimumPreparedCount = Math.min(
    loadedSolutionKeys.length,
    Math.max(PAGE_SIZE * 2, visibleCount)
  );
  $: if (preparedCount < minimumPreparedCount) preparedCount = minimumPreparedCount;
  $: if (preparedCount > loadedSolutionKeys.length) preparedCount = loadedSolutionKeys.length;
  $: preparedSolutions = loadedSolutionKeys.slice(0, preparedCount).map((key, index) => ({
    ...solutionView(key, targetLines, solutionViewCache),
    index,
    key
  }));
  $: visibleSolutions = preparedSolutions.slice(0, visibleCount).map((solution) => ({
    ...solution,
    probability: solutionProbabilities[solution.key],
    averageScore: solutionAverageScores[solution.key],
    finesse: solutionFinesse[solution.key] ?? [],
    comment: commentForKey?.(solution.key),
    caption: solutionCaptions[solution.index]
  }));
  $: remainingCount = Math.max(0, totalSolutionCount - visibleSolutions.length);
  $: nextPageCount = Math.min(PAGE_SIZE, remainingCount);

  async function showMore() {
    if (loadingMore) return;
    const identity = setIdentity;
    const controller = pageLoadController ?? new AbortController();
    pageLoadController = controller;
    const nextVisibleCount = Math.min(totalSolutionCount, visibleCount + PAGE_SIZE);
    loadingMore = true;
    try {
      await ensureLoaded(nextVisibleCount, identity, controller.signal);
      if (identity !== setIdentity) return;
      visibleCount = Math.min(loadedSolutionKeys.length, nextVisibleCount);
      pageLoadFailed = false;
      await tick();
      if (identity !== setIdentity) return;
      preparedCount = Math.min(loadedSolutionKeys.length, visibleCount + PAGE_SIZE);
      try {
        await ensureLoaded(
          Math.min(totalSolutionCount, nextVisibleCount + PAGE_SIZE),
          identity,
          controller.signal
        );
      } catch {
        // Prefetch is optional. A subsequent explicit request retries and reports failure.
      }
    } catch (error) {
      if (isAbortError(error)) return;
      if (identity === setIdentity) pageLoadFailed = true;
    } finally {
      if (identity === setIdentity) loadingMore = false;
    }
  }

  async function primeInitialPage(identity: string, controller: AbortController) {
    if (loadingMore) return;
    loadingMore = true;
    try {
      await ensureLoaded(Math.min(solutionCount, PAGE_SIZE), identity, controller.signal);
      if (identity !== setIdentity) return;
      visibleCount = Math.min(PAGE_SIZE, loadedSolutionKeys.length);
      pageLoadFailed = false;
      await tick();
      if (identity !== setIdentity) return;
      try {
        await ensureLoaded(Math.min(solutionCount, PAGE_SIZE * 2), identity, controller.signal);
      } catch {
        // The first page remains usable even if speculative loading fails.
      }
    } catch (error) {
      if (identity === setIdentity && !isAbortError(error)) pageLoadFailed = true;
    } finally {
      if (identity === setIdentity) loadingMore = false;
    }
  }

  function retryInitialPage() {
    if (loadingMore || !loadSolutionPage) return;
    const controller = pageLoadController ?? new AbortController();
    pageLoadController = controller;
    void primeInitialPage(setIdentity, controller);
  }

  async function ensureLoaded(target: number, identity: string, signal: AbortSignal) {
    if (!loadSolutionPage) return;
    while (loadedSolutionKeys.length < target) {
      throwIfAborted(signal);
      if (identity !== setIdentity) throw stalePageError();
      const offset = loadedSolutionKeys.length;
      const limit = Math.min(PAGE_SIZE, target - offset);
      const response = await loadSolutionPage(offset, limit, signal);
      throwIfAborted(signal);
      if (identity !== setIdentity) throw stalePageError();
      if (
        !Number.isSafeInteger(response.total) ||
        response.total !== solutionCount ||
        !Array.isArray(response.keys) ||
        response.keys.length === 0 ||
        response.keys.length > limit ||
        response.keys.some((key) => typeof key !== 'string')
      ) {
        throw new Error('Solution gallery page does not match the completed result.');
      }
      loadedSolutionKeys = [...loadedSolutionKeys, ...response.keys];
      pageTotal = response.total;
    }
  }

  function abortPageLoads(message: string) {
    if (!pageLoadController || pageLoadController.signal.aborted) return;
    const error = new Error(message);
    error.name = 'AbortError';
    pageLoadController.abort(error);
  }

  function throwIfAborted(signal: AbortSignal) {
    if (!signal.aborted) return;
    if (signal.reason instanceof Error) throw signal.reason;
    const error = new Error('Solution gallery page load was aborted.');
    error.name = 'AbortError';
    throw error;
  }

  function stalePageError() {
    const error = new Error('Solution gallery result was replaced.');
    error.name = 'AbortError';
    return error;
  }

  function isAbortError(error: unknown): boolean {
    return error instanceof Error && error.name === 'AbortError';
  }

  function probabilityLabel(value: string): string {
    const probability = Number(value);
    if (!Number.isFinite(probability) || probability < 0 || probability > 1) return '—';
    return workspaceNumberFormats(language).percent.format(probability);
  }

  function scoreLabel(value: string): string {
    const score = Number(value);
    if (!Number.isFinite(score)) return value;
    return workspaceNumberFormats(language).decimal.format(score);
  }

  function solutionOrdinal(index: number): string {
    try {
      return (BigInt(solutionOrdinalBase) + BigInt(index + 1)).toString();
    } catch {
      return String(index + 1);
    }
  }

  function pageWithComment(
    page: SolutionExportPage | null,
    comment: string | undefined
  ): SolutionExportPage | null {
    return page && comment ? { ...page, comment } : page;
  }

  function solutionView(
    key: string,
    lines: number,
    cache: Map<string, SolutionView>
  ): SolutionView {
    const cached = cache.get(key);
    if (cached) return cached;
    const view = solutionBoardPreviewFromKey(key, lines);
    cache.set(key, view);
    return view;
  }
</script>

{#if visibleSolutions.length}
  {#if totalSolutionCount > PAGE_SIZE}
    <p class="gallery-status">
      {label('resultLimited', { count: visibleSolutions.length, total: totalSolutionCount })}
    </p>
  {/if}

  <ol class="solution-gallery">
    {#each visibleSolutions as solution (`${solution.index}:${solution.key}`)}
      <li data-solution-key={solution.key}>
        <div class="solution-heading">
          <div>
            {#if allowMandatorySelection}
              <label class="mandatory-choice" title={label('solutionNumber', { number: solutionOrdinal(solution.index) })}>
                <input type="checkbox" checked={mandatorySolutionKeys.includes(solution.key)}
                  aria-label={`${componentMessage(language, 'mandatorySolutions')}: ${label('solutionNumber', { number: solutionOrdinal(solution.index) })}`}
                  on:change={() => dispatch('toggleMandatory', solution.key)} />
                <strong>{label('solutionNumber', { number: solutionOrdinal(solution.index) })}</strong>
              </label>
            {:else}
              <strong class="solution-title" title={label('solutionNumber', { number: solutionOrdinal(solution.index) })}>{label('solutionNumber', { number: solutionOrdinal(solution.index) })}</strong>
            {/if}
            <div class="solution-metrics">
              {#if solution.probability}
                <span class="solution-probability">
                  {label('solutionProbability')}: {probabilityLabel(solution.probability.probability)}
                  {#if !solution.probability.probability_complete} ({label('incomplete')}){/if}
                </span>
              {/if}
              {#if solution.averageScore}
                <span class="solution-probability">
                  {label('solutionAverageScore')}: {scoreLabel(solution.averageScore.average_score)}
                  {#if !solution.averageScore.score_complete} ({label('incomplete')}){/if}
                </span>
              {/if}
              {#each solution.finesse as finesse}
                <span class="solution-probability">
                  {label('finesseSolutionAverageInputs')}
                  ({label(finesse.policy === 'oracle' ? 'finesseOraclePolicy' : 'finesseVisibleSevenPolicy')}):
                  {formatFinesseInputCount(finesse.average_inputs, language)}
                  {#if !finesse.complete} ({label('finesseMaterialized')}){/if}
                </span>
              {/each}
            </div>
          </div>
          <SolutionCopyButton
            page={pageWithComment(solution.page, solution.comment)}
            finesseWitness={representativeWitnessExportForSolution(
              representativeWitness,
              solution.key,
              solution.finesse
            )}
            format={copyFormat}
            {language}
          />
        </div>

        <SolutionBoardPreview
          board={solution.board}
          ariaLabel={label('solutionBoard', { number: solutionOrdinal(solution.index) })}
          invalidLabel={label('invalidSolutionKey')}
        />
        {#if solution.caption}
          <p class="solution-caption">{solution.caption}</p>
        {/if}
      </li>
    {/each}
  </ol>

  {#if remainingCount > 0}
    <div class="load-more-row">
      <button type="button" on:click={showMore} disabled={loadingMore}>
        {label('showMore', { count: nextPageCount })}
      </button>
    </div>
    {#if pageLoadFailed}
      <div class="invalid-solution" role="alert">
        <AlertTriangle size={18} />
        <span>{label('solutionPageLoadFailed')}</span>
      </div>
    {/if}
  {/if}
{:else if pageLoadFailed}
  <div class="invalid-solution" role="alert">
    <AlertTriangle size={18} />
    <span>{label('solutionPageLoadFailed')}</span>
  </div>
  <div class="load-more-row">
    <button type="button" on:click={retryInitialPage} disabled={loadingMore}>
      {label('showMore', { count: Math.min(PAGE_SIZE, solutionCount) })}
    </button>
  </div>
{/if}

<style>
  .mandatory-choice { align-items: center; display: flex; cursor: pointer; gap: 6px; min-width: 0; max-width: 100%; white-space: nowrap; }
  .mandatory-choice input { flex: 0 0 16px; height: 16px; width: 16px; margin: 0; }
  .mandatory-choice strong, .solution-title { display: block; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; word-break: keep-all; }
  @media (pointer: coarse) { .mandatory-choice { min-height: 44px; } }
  .gallery-status {
    color: #68736f;
    font-size: 12px;
    margin: 0 0 12px;
  }

  .solution-gallery {
    display: grid;
    gap: 12px;
    grid-template-columns: repeat(auto-fill, minmax(154px, 1fr));
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .solution-gallery li {
    background: #f3f5f4;
    border: 1px solid #d7ded9;
    border-radius: 6px;
    min-width: 0;
    padding: 10px;
  }

  .solution-heading {
    align-items: start;
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 8px;
    min-width: 0;
    margin-bottom: 8px;
  }

  .solution-caption {
    color: #596560;
    font-size: 11px;
    line-height: 1.45;
    margin: 8px 0 0;
    overflow-wrap: anywhere;
  }

  .solution-heading > div { min-width: 0; }

  .solution-heading strong {
    color: #4d5955;
    font-size: 11px;
  }

  .solution-metrics {
    display: flex;
    flex-wrap: wrap;
    gap: 2px 8px;
    margin-top: 2px;
  }

  .solution-probability {
    color: #075f58;
    font-size: 10px;
    font-weight: 700;
    overflow-wrap: anywhere;
  }

  .invalid-solution {
    align-items: center;
    color: #9a4e43;
    display: flex;
    font-size: 11px;
    gap: 8px;
    min-height: 72px;
    padding: 10px;
  }

  .load-more-row {
    display: flex;
    justify-content: center;
    padding-top: 18px;
  }

  .load-more-row button {
    background: #ffffff;
    border: 1px solid #aebbb6;
    border-radius: 5px;
    color: #174a45;
    cursor: pointer;
    font: inherit;
    font-size: 12px;
    font-weight: 750;
    min-height: 36px;
    padding: 0 16px;
  }

  @media (max-width: 520px) {
    .solution-gallery {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }

  @media (max-width: 390px) {
    .solution-gallery {
      grid-template-columns: 1fr;
    }
  }
</style>
