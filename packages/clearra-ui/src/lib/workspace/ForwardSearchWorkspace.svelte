<script lang="ts">
  import { pushState, replaceState } from '$app/navigation';
  import { page } from '$app/stores';
  import { createWorkspaceElapsedTimer } from './workspaceElapsedTimer';
  import { componentMessage } from '../i18n/componentCatalog';
  import { readWorkspaceLanguage, persistWorkspaceLanguage } from './workspaceLanguagePreference';
  import { getContext, onDestroy, onMount, tick } from 'svelte';
  import { get } from 'svelte/store';

  import {
    cancelDesktopJob,
    clearDesktopTerminalResult,
    desktopJobState,
    disposeDesktopJobPolling,
    resumeDesktopJobPolling,
    startDesktopJob,
    updateDesktopRequest
  } from '../stores';

  import {
    CPU_ONLY_RUNTIME_WARMUP_POLICY,
    HOST_CAPABILITY_SNAPSHOT_CONTEXT,
    automaticWorkerAuthority,
    clearWasmTerminalResult,
    sharedBrowserHostCapabilitySnapshot,
    updateWasmCommandText,
    wasmWorkerState,
    WasmTerminalWorkerController,
    type HostCapabilitySnapshot
  } from '../wasm';
  import ForwardSearchControls from './ForwardSearchControls.svelte';
  import ForwardSearchResult from './ForwardSearchResult.svelte';
  import WorkspaceBoardEditor from './WorkspaceBoardEditor.svelte';
  import WorkspaceShell from './WorkspaceShell.svelte';
  import {
    buildForwardSearchCommand,
    createDefaultForwardSearchRequest,
    forwardSourcePieceCount,
    forwardToolLabel,
    forwardSearchRequestForDesktop,
    forwardSearchValidationCodes,
    useForwardRepresentative,
    trimForwardBoardMask,
    type ForwardDamageAggregation,
    type ForwardSearchRequest,
    type ForwardTool
  } from './forwardSearchModel';
  import { workspaceMessage, type WorkspaceLanguage } from './workspaceI18n';
  import { workspaceViewFromDesktop, workspaceViewFromWasm, type WorkspaceRuntimeStatus } from './workspaceRuntime';

  export let tool: ForwardTool;
  export let workerFactory: (() => Worker) | null = null;
  export let runtime: 'web' | 'desktop' = 'web';

  const hostCapabilitySnapshot =
    getContext<HostCapabilitySnapshot>(HOST_CAPABILITY_SNAPSHOT_CONTEXT) ??
    sharedBrowserHostCapabilitySnapshot();
  const workerController = new WasmTerminalWorkerController(
    workerFactory,
    hostCapabilitySnapshot
  );
  type FieldState = { height: number; mask: string };
  let workspaceShell: { scrollWorkspaceIntoView: () => void } | null = null;
  let boardEditor: { applyForwardField: (mask: bigint, height: number) => void } | null = null;
  let request = createDefaultForwardSearchRequest(tool);
  let language: WorkspaceLanguage = 'en';
  let elapsedMs = 0;
  let elapsedTimerRunning = false;
  const elapsedTimer = createWorkspaceElapsedTimer((value, running) => {
    elapsedMs = value;
    elapsedTimerRunning = running;
  });
  let resultHeight = request.height;
  let resultInitialBoardMask = request.boardMask;
  let resultDamageAggregation: ForwardDamageAggregation = request.damageAggregation;
  let resultMinimumDamage = request.minimumDamage;
  let resultRepresentative = false;
  let workerCount = 1;
  let disposed = false;

  $: workerController.setWorkerFactory(workerFactory);
  $: workerAuthority = automaticWorkerAuthority(
    hostCapabilitySnapshot,
    request.useAllLogicalProcessors
  );
  $: if (request.tool !== tool) request = createDefaultForwardSearchRequest(tool);
  $: runtimeView = runtime === 'web'
    ? workspaceViewFromWasm($wasmWorkerState)
    : workspaceViewFromDesktop($desktopJobState);
  $: piecesNeeded = forwardSourcePieceCount(request);
  $: validationCodes = forwardSearchValidationCodes(request, piecesNeeded);
  $: active = runtimeView.status === 'running' || runtimeView.status === 'cancelling';
  $: label = (key: Parameters<typeof workspaceMessage>[1]) => workspaceMessage(language, key);
  $: toolLabelKey = forwardToolLabel[tool];
  $: if (tool === 'build-100') restoreField($page.state);
  $: if (isTerminal(runtimeView.status) && elapsedTimerRunning) elapsedTimer.stop();

  onMount(() => {
    language = readWorkspaceLanguage();
    workerCount = automaticWorkerCount(request.useAllLogicalProcessors);
    if (runtime === 'web') {
      clearWasmTerminalResult();
      workerController.prewarm(
        workerCount,
        false,
        CPU_ONLY_RUNTIME_WARMUP_POLICY,
        automaticWorkerAuthority(
          hostCapabilitySnapshot,
          request.useAllLogicalProcessors
        )
      );
    } else {
      clearDesktopTerminalResult();
      resumeDesktopJobPolling();
    }
    const handlePageHide = () => disposeWorkspace();
    window.addEventListener('pagehide', handlePageHide);
    return () => window.removeEventListener('pagehide', handlePageHide);
  });

  onDestroy(disposeWorkspace);

  function disposeWorkspace() {
    if (disposed) return;
    disposed = true;
    elapsedTimer.stop();
    if (runtime === 'desktop') {
      const desktopState = get(desktopJobState);
      const desktopJobActive =
        desktopState.jobId !== null ||
        desktopState.status === 'running' ||
        desktopState.status === 'cancelling';
      if (desktopJobActive) {
        // Keep the shared poller alive until the host confirms cancellation;
        // otherwise a route change can orphan the native job.
        void cancelDesktopJob();
      } else {
        disposeDesktopJobPolling();
        clearDesktopTerminalResult();
      }
      return;
    }
    workerController.dispose();
    clearWasmTerminalResult();
  }

  function setLanguage(next: WorkspaceLanguage) {
    language = next;
    persistWorkspaceLanguage(next);
  }

  function setHeight(value: number) {
    const height = Math.max(1, Math.min(24, Math.trunc(value || 1)));
    request = {
      ...request,
      height,
      boardMask: trimForwardBoardMask(request.boardMask, height)
    };
  }

  function setBoardMask(boardMask: bigint, height = request.height) {
    request = { ...request, height, boardMask: trimForwardBoardMask(boardMask, height) };
  }

  function restoreField(state: { clearraBuildField?: FieldState }) {
    const saved = state?.clearraBuildField;
    if (!saved || !Number.isInteger(saved.height) || saved.height < 1 || saved.height > 24 ||
        !/^0x[0-9a-f]{1,60}$/i.test(saved.mask)) return;
    const mask = BigInt(saved.mask);
    if (request.height !== saved.height || request.boardMask !== mask) setBoardMask(mask, saved.height);
  }

  async function selectField(mask: bigint) {
    if (tool !== 'build-100' || active || !boardEditor) return;
    const height = Math.max(request.height, Math.ceil(mask.toString(2).length / 10));
    if (mask !== request.boardMask || height !== request.height) {
      // Shallow navigation keeps the current results mounted. Record the actual
      // editor contents, including any manual edits made after the last search.
      const state = (board: bigint, rows: number) => ({
        ...$page.state, clearraBuildField: { mask: '0x' + board.toString(16), height: rows }
      });
      replaceState('', state(request.boardMask, request.height));
      pushState('', state(mask, height));
      boardEditor.applyForwardField(mask, height);
      await tick();
    }
    workspaceShell?.scrollWorkspaceIntoView();
  }

  function importBoard(existingMask: bigint, height: number) {
    const nextHeight = Math.max(request.height, Math.max(1, Math.min(24, height)));
    request = {
      ...request,
      height: nextHeight,
      boardMask: trimForwardBoardMask(existingMask, nextHeight)
    };
  }

  function updateRequest(next: ForwardSearchRequest) {
    const useAllChanged = next.useAllLogicalProcessors !== request.useAllLogicalProcessors;
    if (useAllChanged) {
      workerCount = automaticWorkerCount(next.useAllLogicalProcessors);
      if (runtime === 'web') {
        workerController.prewarm(
          workerCount,
          false,
          CPU_ONLY_RUNTIME_WARMUP_POLICY,
          automaticWorkerAuthority(
            hostCapabilitySnapshot,
            next.useAllLogicalProcessors
          )
        );
      }
    }
    request = { ...next, tool };
  }

  function automaticWorkerCount(useAllLogicalProcessors: boolean): number {
    return automaticWorkerAuthority(
      hostCapabilitySnapshot,
      useAllLogicalProcessors
    ).workersEffective;
  }

  async function run() {
    if (active || validationCodes.length) return;
    resultHeight = request.height;
    resultInitialBoardMask = request.boardMask;
    resultDamageAggregation = request.damageAggregation;
    resultMinimumDamage = request.minimumDamage;
    resultRepresentative = useForwardRepresentative(request);
    if (runtime === 'web') {
      updateWasmCommandText(buildForwardSearchCommand(request, workerCount));
      if (workerController.run()) elapsedTimer.start();
      return;
    }
    updateDesktopRequest(forwardSearchRequestForDesktop(request, language, workerCount));
    elapsedTimer.start();
    await startDesktopJob();
  }

  async function cancel() {
    if (!active) return;
    if (runtime === 'web') workerController.cancel();
    else await cancelDesktopJob();
  }

  function isTerminal(status: WorkspaceRuntimeStatus): boolean {
    return (
      status === 'completed' ||
      status === 'failed' ||
      status === 'cancelled' ||
      status === 'terminated'
    );
  }

</script>

<svelte:head>
  <title>{label(toolLabelKey)} · Clearra</title>
  <meta name="description" content={componentMessage(language, 'surfaceExactForwardDamageSpinAndRenSearchWorkspace')} />
</svelte:head>

<WorkspaceShell
    bind:this={workspaceShell}
    activeMode={tool}
    {language}
    {active}
    statusLabel={label(runtimeView.status)}
    workspaceLabel={label(toolLabelKey)}
    dimensionLabel={label('fieldHeight')}
    dimensionValue={request.height}
    dimensionMin={1}
    dimensionMax={24}
    cancelLabel={label('cancel')}
    runLabel={label('run')}
    runDisabled={validationCodes.length > 0}
    on:language={(event) => setLanguage(event.detail)}
    on:dimension={(event) => setHeight(event.detail)}
    on:cancel={cancel}
    on:run={run}
  >
  <WorkspaceBoardEditor
    bind:this={boardEditor}
    slot="editor"
    mode="forward"
    height={request.height}
    existingMask={request.boardMask}
    targetMask={0n}
    {piecesNeeded}
    {language}
    on:change={(event) => setBoardMask(event.detail.existingMask, event.detail.height)}
    on:import={(event) => importBoard(event.detail.existingMask, event.detail.height)}
  />
  <ForwardSearchControls slot="controls" {request} {language} {workerAuthority} on:change={(event) => updateRequest(event.detail)} />
  <ForwardSearchResult
    slot="result"
    report={runtimeView.searchReport}
    publicFailures={runtimeView.publicFailures}
    status={runtimeView.status}
    {elapsedMs}
    progressLabel={runtimeView.progressLabel}
    progressDone={runtimeView.progressDone}
    progressTotal={runtimeView.progressTotal}
    progressTelemetry={runtimeView.progressTelemetry}
    forwardPatternDone={runtimeView.forwardPatternDone}
    forwardPatternTotal={runtimeView.forwardPatternTotal}
    {language}
    height={resultHeight}
    initialBoardMask={resultInitialBoardMask}
    damageAggregation={resultDamageAggregation}
    minimumDamage={resultMinimumDamage}
    representativePerQueue={resultRepresentative}
    on:selectField={(event) => selectField(event.detail)}
    {tool}
  />
</WorkspaceShell>
