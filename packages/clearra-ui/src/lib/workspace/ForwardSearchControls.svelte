<script lang="ts">
  import { Database, Flame, RotateCw } from '@lucide/svelte';
  import { createEventDispatcher } from 'svelte';

  import {
    MAX_FORWARD_CHAIN,
    spinCategoryOptions,
    multipleForwardQueues,
    withForwardGuarantee,
    type ForwardGuarantee,
    type ForwardGuaranteeDepth,
    type ForwardDamageAggregation,
    type ForwardSearchRequest,
    type ForwardSpinCategory,
    type ForwardSpinLines,
    type ForwardSearchValidationCode
  } from './forwardSearchModel';
  import RuleProfileSelect from './RuleProfileSelect.svelte';
  import SpinProfileSelect from './SpinProfileSelect.svelte';
  import QueueTextInput from '../components/QueueTextInput.svelte';
  import QueuePatternHelp from './QueuePatternHelp.svelte';
  import WorkspaceControlPanel from './WorkspaceControlPanel.svelte';
  import WorkerAuthorityStatus from './WorkerAuthorityStatus.svelte';
  import type { WorkerAuthorityReport } from '../wasm';
  import { workspaceMessage, type WorkspaceLanguage } from './workspaceI18n';

  export let request: ForwardSearchRequest;
  export let language: WorkspaceLanguage;
  export let validationCodes: ForwardSearchValidationCode[];
  export let workerAuthority: WorkerAuthorityReport;

  const dispatch = createEventDispatcher<{ change: ForwardSearchRequest }>();
  $: label = (key: Parameters<typeof workspaceMessage>[1]) => workspaceMessage(language, key);
  $: toolLabelKey = request.tool === 'damage'
    ? 'maximumDamage'
    : request.tool === 'spin-finder'
      ? 'spinFinder'
      : 'maximumRen';
  $: categoryOptions = spinCategoryOptions(request.spinProfile);
  $: if (!categoryOptions.includes(request.spinCategory)) update({ spinCategory: 'any' });

  function update(change: Partial<ForwardSearchRequest>) {
    dispatch('change', { ...request, ...change });
  }
</script>

<WorkspaceControlPanel ariaLabel={label(toolLabelKey)}>
  <section class="workspace-control-section">
    <h2 class="workspace-control-heading"><Database size={16} strokeWidth={1.8} />{label('source')}</h2>
    <div class="workspace-field queue-field">
      <label class="workspace-field-label" for="forward-queue-input">{label('queuePattern')}</label>
      <QueueTextInput
        class="workspace-queue-input"
        id="forward-queue-input"
        value={request.queue}
        placeholder="P7 / [^T]4 / TZOISLJ"
        spellcheck="false"
        aria-invalid={validationCodes.includes('forward_queue_invalid')}
        on:value={(event) => update({ queue: event.detail })}
      />
    </div>
    <QueuePatternHelp {language} />
    {#if request.tool !== 'ren'}
      <label class="workspace-field wide guarantee">
        <span>{label('forwardGuarantee')}</span>
        <select value={request.guarantee} on:change={(event) =>
          update(withForwardGuarantee(request, (event.currentTarget as HTMLSelectElement).value as ForwardGuarantee))}>
          <option value="off">{label('forwardOrdinary')}</option>
          <option value="build">{label('forwardBuildAll')}</option>
          {#if request.tool === 'damage'}
            <option value="damage">{label('forwardDamageAll')}</option>
          {:else}
            <option value="spin">{label('forwardSpinAll')}</option>
          {/if}
        </select>
      </label>
      {#if request.guarantee !== 'off'}
        <p class="guarantee-help">{label(request.guarantee === 'build' ? 'forwardBuildHelp' : request.guarantee === 'damage' ? 'forwardDamageHelp' : 'forwardSpinHelp')}</p>
        <label class="workspace-field wide guarantee">
          <span>{label('forwardDepth')}</span>
          <select value={request.guaranteeDepth} on:change={(event) =>
            update({ guaranteeDepth: (event.currentTarget as HTMLSelectElement).value as ForwardGuaranteeDepth })}>
            <option value="within">{label('forwardWithin')}</option>
            <option value="all">{label('forwardLast')}</option>
          </select>
        </label>
        <p class="guarantee-help">{label('forwardMirrorAuto')}</p>
      {/if}
    {/if}
    {#if request.guarantee === 'off' && multipleForwardQueues(request.queue)}
      <div class="workspace-switch-row">
        <label class="workspace-switch-label">
          <input type="checkbox" checked={request.representativePerQueue}
            on:change={(event) => update({ representativePerQueue: (event.currentTarget as HTMLInputElement).checked })} />
          <span class="workspace-switch" aria-hidden="true"></span>
          <span>{label('forwardRepresentative')}</span>
        </label>
      </div>
    {/if}

    <div class="workspace-switch-row">
      <label class="workspace-switch-label">
        <input
          type="checkbox"
          checked={request.holdEnabled}
          on:change={(event) => update({ holdEnabled: (event.currentTarget as HTMLInputElement).checked })}
        />
        <span class="workspace-switch" aria-hidden="true"></span>
        <span>{label('hold')}</span>
      </label>
    </div>
  </section>

  <section class="workspace-control-section">
    <h2 class="workspace-control-heading">
      {#if request.tool === 'damage'}<Flame size={16} strokeWidth={1.8} />{:else if request.tool === 'spin-finder'}<RotateCw size={16} strokeWidth={1.8} />{:else}<Database size={16} strokeWidth={1.8} />{/if}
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

    {#if request.tool !== 'ren'}<div class="b2b-preservation-control">
      <label class="workspace-switch-label">
        <input
          type="checkbox"
          checked={request.preserveB2B}
          on:change={(event) => update({ preserveB2B: (event.currentTarget as HTMLInputElement).checked })}
        />
        <span class="workspace-switch" aria-hidden="true"></span>
        <span>{label('preserveB2B')}</span>
      </label>
    </div>{/if}
    <div class="worker-policy-control">
      <label class="workspace-switch-label">
        <input
          type="checkbox"
          checked={request.useAllLogicalProcessors}
          on:change={(event) => update({
            useAllLogicalProcessors: (event.currentTarget as HTMLInputElement).checked
          })}
        />
        <span class="workspace-switch" aria-hidden="true"></span>
        <span>{label('useAllThreads')}</span>
      </label>
      <WorkerAuthorityStatus authority={workerAuthority} {language} />
    </div>

  {#if request.tool === 'damage'}
    {#if request.guarantee === 'off'}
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
    {/if}
    {#if request.guarantee === 'damage' || (request.guarantee === 'off' && request.damageAggregation === 'at-least')}
      <label class="workspace-field wide">
        <span>{label('minimumDamage')}</span>
        <input
          type="number"
          min={request.guarantee === 'damage' ? 1 : 0}
          max="4294967295"
          step="1"
          value={request.minimumDamage}
          on:input={(event) => update({ minimumDamage: Number((event.currentTarget as HTMLInputElement).value) })}
        />
      </label>
    {/if}
    <div class="workspace-field-grid">
      <label class="workspace-field">
        <span>{label('initialCombo')}</span>
        <input type="number" min="0" max={MAX_FORWARD_CHAIN} step="1" value={request.initialCombo} on:input={(event) => update({ initialCombo: Number((event.currentTarget as HTMLInputElement).value) })} />
      </label>
      <label class="workspace-field">
        <span>{label('initialB2B')}</span>
        <input type="number" min="0" max={MAX_FORWARD_CHAIN} step="1" value={request.initialB2B} on:input={(event) => update({ initialB2B: Number((event.currentTarget as HTMLInputElement).value) })} />
      </label>
    </div>
  {:else if request.tool === 'spin-finder' && request.guarantee !== 'build'}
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

  {#if validationCodes.length}
    <div class="workspace-validation" role="alert">
      {#each validationCodes as code}<p>{label(code)}</p>{/each}
    </div>
  {/if}
</WorkspaceControlPanel>

<style>
  .damage-mode, .guarantee { margin-top: 12px; }
  .b2b-preservation-control { display: grid; gap: 5px; margin-top: 14px; }
  .worker-policy-control { display: grid; gap: 5px; margin-top: 14px; }
  .queue-field :global(input[aria-invalid='true']) { border-color: #bd5a3d; }
  .ren-semantics, .guarantee-help { color: #60706a; font-size: 11px; line-height: 1.5; margin: 12px 0 0; }
</style>
