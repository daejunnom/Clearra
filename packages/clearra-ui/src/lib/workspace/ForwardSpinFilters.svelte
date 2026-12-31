<script lang="ts" generics="Lines extends ForwardLineFilter">
  import { createEventDispatcher } from 'svelte';
  import type { ForwardLineFilter, ForwardSpinCategory } from './forwardSearchModel';
  import { workspaceMessage, type WorkspaceLanguage } from './workspaceI18n';

  export let language: WorkspaceLanguage;
  export let lines: Lines;
  export let maxLines = 4;
  export let category: ForwardSpinCategory = 'any';
  export let showCategory = false;
  const dispatch = createEventDispatcher<{ change: { lines: Lines; category: ForwardSpinCategory } }>();
  $: counts = Array.from({ length: maxLines }, (_, i) => i + 1);
  $: label = (key: Parameters<typeof workspaceMessage>[1]) => workspaceMessage(language, key);
</script>

<div class="workspace-field-grid">
  <label class="workspace-field">
    <span>{label('spinLines')}</span>
    <select value={lines} on:change={(event) => dispatch('change', {
      lines: event.currentTarget.value as Lines, category
    })}>
      <option value="any">{label('any')}</option>
      <option value="0">0</option>
      {#each counts as count}
        <option value={String(count)}>{count}</option>
      {/each}
      {#each counts as count}
        <option value={count + '+'}>{count} {label('orMoreLines')}</option>
      {/each}
    </select>
  </label>
  {#if showCategory}
    <label class="workspace-field">
      <span>{label('spinPieceGroup')}</span>
      <select value={category} on:change={(event) => dispatch('change', {
        lines, category: event.currentTarget.value as ForwardSpinCategory
      })}>
        <option value="any">{label('any')}</option>
        <option value="t">T</option>
        <option value="other">{label('nonTPieces')}</option>
      </select>
    </label>
  {/if}
</div>
