<script lang="ts">
  import { Blocks, ChevronDown, ChevronUp, Database, Flame, Plus, RotateCw, Trash2 } from '@lucide/svelte';
  import { createEventDispatcher } from 'svelte';

  import { componentMessage } from '../i18n/componentCatalog';
  import ForwardSpinFilters from './ForwardSpinFilters.svelte';

  import {
    MAX_FORWARD_CHAIN,
    spinCategoryOptions,
    multipleForwardQueues,
    forwardToolLabel,
    type ForwardDamageAggregation,
    type ForwardSearchRequest,
    type ForwardSpinStep
  } from './forwardSearchModel';
  import RuleProfileSelect from './RuleProfileSelect.svelte';
  import SpinProfileSelect from './SpinProfileSelect.svelte';
  import WorkspaceSupplyInput from './WorkspaceSupplyInput.svelte';
  import WorkspaceToggle from './WorkspaceToggle.svelte';
  import QueuePatternHelp from './QueuePatternHelp.svelte';
  import WorkspaceControlPanel from './WorkspaceControlPanel.svelte';
  import WorkerAuthorityStatus from './WorkerAuthorityStatus.svelte';
  import type { WorkerAuthorityReport } from '../wasm';
  import { workspaceMessage, type WorkspaceLanguage } from './workspaceI18n';

  export let request: ForwardSearchRequest;
  export let language: WorkspaceLanguage;
  export let workerAuthority: WorkerAuthorityReport;

  const dispatch = createEventDispatcher<{ change: ForwardSearchRequest }>();
  $: label = (key: Parameters<typeof workspaceMessage>[1]) => workspaceMessage(language, key);
  $: toolLabelKey = forwardToolLabel[request.tool];
  $: categoryOptions = spinCategoryOptions(request.spinProfile);
  $: if (!categoryOptions.includes(request.spinCategory)) update({ spinCategory: 'any' });

  function update(change: Partial<Omit<ForwardSearchRequest, 'tool'>>) {
    dispatch('change', { ...request, ...change });
  }

  function changeSpin(index: number, change: Partial<ForwardSpinStep>) {
    const spinSequence = request.spinSequence.slice();
    spinSequence[index] = { ...spinSequence[index], ...change };
    update({ spinSequence });
  }

  function moveSpin(index: number, delta: -1 | 1) {
    const spinSequence = request.spinSequence.slice();
    const next = index + delta;
    [spinSequence[index], spinSequence[next]] = [spinSequence[next], spinSequence[index]];
    update({ spinSequence });
  }
</script>

<WorkspaceControlPanel ariaLabel={label(toolLabelKey)}>
  <section class="workspace-control-section">
    <h2 class="workspace-control-heading"><Database size={16} strokeWidth={1.8} />{label('source')}</h2>
    <WorkspaceSupplyInput value={request.queue} {language}
      on:value={(event) => update({ queue: event.detail })} />
    <QueuePatternHelp {language} />
    {#if request.tool !== 'build-100' && multipleForwardQueues(request.queue)}
      <div class="workspace-switch-row">
        <WorkspaceToggle label={label('forwardRepresentative')} checked={request.representativePerQueue}
          on:change={(event) => update({ representativePerQueue: event.detail })} />
      </div>
    {/if}

    <div class="workspace-switch-row">
      <WorkspaceToggle label={label('hold')} checked={request.holdEnabled}
        on:change={(event) => update({ holdEnabled: event.detail })} />
    </div>
  </section>

  <section class="workspace-control-section">
    <h2 class="workspace-control-heading">
      {#if request.tool === 'damage'}<Flame size={16} strokeWidth={1.8} />{:else if request.tool === 'spin-finder'}<RotateCw size={16} strokeWidth={1.8} />{:else if request.tool === 'build-100'}<Blocks size={16} strokeWidth={1.8} />{:else}<Database size={16} strokeWidth={1.8} />{/if}
      {label(toolLabelKey)}
    </h2>
    <div class="workspace-field-grid">
      <RuleProfileSelect value={request.rule} {language}
        on:change={(event) => update({ rule: event.detail })} />
      {#if request.tool !== 'ren'}
        <SpinProfileSelect value={request.spinProfile} {language}
          on:change={(event) => update({ spinProfile: event.detail })} />
      {/if}
    </div>

    {#if request.tool !== 'ren'}
      <div class="workspace-switch-row">
        <WorkspaceToggle label={label('preserveB2B')} checked={request.preserveB2B}
          on:change={(event) => update({ preserveB2B: event.detail })} />
      </div>
    {/if}
    <div class="worker-policy-control">
      <WorkspaceToggle label={label('useAllThreads')} checked={request.useAllLogicalProcessors}
        on:change={(event) => update({ useAllLogicalProcessors: event.detail })} />
      <WorkerAuthorityStatus authority={workerAuthority} {language} />
    </div>

  {#if request.tool === 'damage'}
    <label class="workspace-field wide damage-mode">
      <span>{label('damageResultMode')}</span>
      <div class="workspace-segmented two" role="group" aria-label={label('damageResultMode')}>
        {#each ['maximum', 'at-least'] as mode}
          <button
            type="button"
            class:active={request.damageAggregation === mode}
            on:click={() => update({ damageAggregation: mode as ForwardDamageAggregation })}
          >{label(mode === 'maximum' ? 'maximumDamageOnly' : 'damageAtLeast')}</button>
        {/each}
      </div>
    </label>
    {#if request.damageAggregation === 'at-least'}
      <label class="workspace-field wide">
        <span>{label('minimumDamage')}</span>
        <input
          type="number"
          min="0"
          max="4294967295"
          step="1"
          value={request.minimumDamage}
          on:input={(event) => update({ minimumDamage: event.currentTarget.valueAsNumber })}
        />
      </label>
    {/if}
    <div class="workspace-field-grid">
      <label class="workspace-field">
        <span>{label('initialCombo')}</span>
        <input type="number" min="0" max={MAX_FORWARD_CHAIN} step="1" value={request.initialCombo}
          on:input={(event) => update({ initialCombo: event.currentTarget.valueAsNumber })} />
      </label>
      <label class="workspace-field">
        <span>{label('initialB2B')}</span>
        <input type="number" min="0" max={MAX_FORWARD_CHAIN} step="1" value={request.initialB2B}
          on:input={(event) => update({ initialB2B: event.currentTarget.valueAsNumber })} />
      </label>
    </div>
  {:else if request.tool === 'spin-finder'}
    <ForwardSpinFilters {language} lines={request.spinLines} category={request.spinCategory}
      showCategory={categoryOptions.length > 1}
      on:change={({ detail }) => update({ spinLines: detail.lines, spinCategory: detail.category })} />
  {:else if request.tool === 'ren'}
    <p class="ren-semantics">{label('renExactSemantics')}</p>
  {/if}
  </section>

  {#if request.tool === 'build-100'}
    <section class="workspace-control-section">
      <div class="sequence-heading">
        <h2 class="workspace-control-heading">
          <RotateCw size={16} strokeWidth={1.8} />{componentMessage(language, 'spinSequence')}
        </h2>
        <button class="add-spin" type="button" on:click={() => update({
          spinSequence: [...request.spinSequence, { kind: 'any', lines: '1+', category: 'any' }]
        })}>
          <Plus size={15} />{componentMessage(language, 'addSpin')}
        </button>
      </div>
      <ol>
        {#each request.spinSequence as step, index}
          {@const n = index + 1}
          {@const up = componentMessage(language, 'moveSpinUp', { n })}
          {@const down = componentMessage(language, 'moveSpinDown', { n })}
          {@const remove = componentMessage(language, 'removeSpin', { n })}
          <li>
            <div class="spin-order">
              <b>{n}</b>
              <div class="workspace-segmented" role="group" aria-label={componentMessage(language, 'spinSequence') + ' ' + n}>
                {#each ['any', 'full', 'mini'] as kind}
                  <button type="button" class:active={step.kind === kind} aria-pressed={step.kind === kind}
                    on:click={() => changeSpin(index, { kind: kind as ForwardSpinStep['kind'] })}>
                    {kind === 'any' ? label('any') : componentMessage(language, kind === 'full' ? 'regularSpin' : 'miniSpin')}
                  </button>
                {/each}
              </div>
              <div class="step-buttons">
                <button type="button" title={up} aria-label={up}
                  disabled={index === 0} on:click={() => moveSpin(index, -1)}><ChevronUp size={16} /></button>
                <button type="button" title={down} aria-label={down}
                  disabled={n === request.spinSequence.length} on:click={() => moveSpin(index, 1)}><ChevronDown size={16} /></button>
                <button type="button" title={remove} aria-label={remove}
                  on:click={() => update({ spinSequence: request.spinSequence.filter((_, i) => i !== index) })}><Trash2 size={15} /></button>
              </div>
            </div>
            <ForwardSpinFilters {language} lines={step.lines} category={step.category}
              showCategory={categoryOptions.length > 1}
              on:change={({ detail }) => changeSpin(index, detail)} />
          </li>
        {/each}
      </ol>
    </section>
  {/if}
</WorkspaceControlPanel>

<style>
  .damage-mode { margin-top: 12px; }
  .worker-policy-control { display: grid; gap: 5px; margin-top: 14px; }
  .ren-semantics { color: #60706a; font-size: 11px; line-height: 1.5; margin: 12px 0 0; }
  .sequence-heading, .spin-order, .step-buttons, .step-buttons button, .add-spin { display: flex; align-items: center; }
  .sequence-heading, .spin-order { gap: 8px; justify-content: space-between; }
  .sequence-heading .workspace-control-heading { margin: 0; }
  .step-buttons button, .add-spin { background: #fff; border: 1px solid #cbd3ce; border-radius: 5px; color: #27403a; cursor: pointer; justify-content: center; min-height: 32px; }
  .add-spin { font-size: 12px; font-weight: 700; gap: 5px; padding: 0 10px; }
  .step-buttons { gap: 4px; }
  .step-buttons button { width: 32px; }
  .step-buttons button:disabled { cursor: default; opacity: .4; }
  .step-buttons button:enabled:hover, .add-spin:hover { color: #075f58; border-color: #16877d; }
  ol { list-style: none; margin: 0; padding: 0; }
  li { margin-top: 14px; }
  li + li { border-top: 1px solid #dfe4e1; padding-top: 14px; }
  .spin-order b { color: #075f58; font-size: 13px; font-variant-numeric: tabular-nums; }
  .spin-order .workspace-segmented { flex: 1; grid-template-columns: .7fr 1.2fr 1fr; }
  .spin-order .workspace-segmented button { padding: 0 3px; }
  @media (pointer: coarse) {
    .step-buttons button, .add-spin { min-height: 44px; }
    .step-buttons button { width: 44px; }
  }
  @media (max-width: 500px) {
    .spin-order { flex-wrap: wrap; }
    .spin-order .workspace-segmented { flex-basis: 100%; order: 1; }
  }
</style>
