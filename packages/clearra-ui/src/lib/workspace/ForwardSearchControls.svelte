<script lang="ts">
  import { Blocks, Database, Flame, RotateCw } from '@lucide/svelte';
  import { createEventDispatcher } from 'svelte';

  import {
    MAX_FORWARD_CHAIN,
    spinCategoryOptions,
    multipleForwardQueues,
    forwardToolLabel,
    type ForwardDamageAggregation,
    type ForwardSearchRequest,
    type ForwardSpinCategory,
    type ForwardSpinLines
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
</script>

<WorkspaceControlPanel ariaLabel={label(toolLabelKey)}>
  <section class="workspace-control-section">
    <h2 class="workspace-control-heading"><Database size={16} strokeWidth={1.8} />{label('source')}</h2>
    <WorkspaceSupplyInput value={request.queue} {language}
      on:value={(event) => update({ queue: event.detail })} />
    <QueuePatternHelp {language} />
    {#if request.tool === 'build-100'}
      <p class="guarantee-help">{label('forwardBuildHelp')}</p>
    {:else if multipleForwardQueues(request.queue)}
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
    <div class="workspace-field-grid">
      <label class="workspace-field">
        <span>{label('spinLines')}</span>
        <select value={request.spinLines} on:change={(event) => {
          const value = (event.currentTarget as HTMLSelectElement).value;
          update({ spinLines: value as ForwardSpinLines });
        }}>
          <option value="any">{label('any')}</option>
          <option value="0">0</option><option value="1">1</option><option value="2">2</option><option value="3">3</option><option value="4">4</option>
          <option value="1+">1 {label('orMoreLines')}</option>
          <option value="2+">2 {label('orMoreLines')}</option>
          <option value="3+">3 {label('orMoreLines')}</option>
          <option value="4+">4 {label('orMoreLines')}</option>
        </select>
      </label>
      {#if categoryOptions.length > 1}
        <label class="workspace-field">
          <span>{label('spinPieceGroup')}</span>
          <select value={request.spinCategory} on:change={(event) => update({ spinCategory: (event.currentTarget as HTMLSelectElement).value as ForwardSpinCategory })}>
            <option value="any">{label('any')}</option>
            <option value="t">T</option>
            <option value="other">{label('nonTPieces')}</option>
          </select>
        </label>
      {/if}
    </div>
  {:else if request.tool === 'ren'}
    <p class="ren-semantics">{label('renExactSemantics')}</p>
  {/if}
  </section>

</WorkspaceControlPanel>

<style>
  .damage-mode { margin-top: 12px; }
  .worker-policy-control { display: grid; gap: 5px; margin-top: 14px; }
  .ren-semantics, .guarantee-help { color: #60706a; font-size: 11px; line-height: 1.5; margin: 12px 0 0; }
</style>
