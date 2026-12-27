<script lang="ts">
  import { createEventDispatcher } from 'svelte';
  import type { ForwardSpinCategory, ForwardSpinLines } from './forwardSearchModel';
  import { workspaceMessage, type WorkspaceLanguage } from './workspaceI18n';

  export let language: WorkspaceLanguage;
  export let lines: ForwardSpinLines;
  export let category: ForwardSpinCategory;
  export let showCategory: boolean;
  const dispatch = createEventDispatcher<{ change: { lines: ForwardSpinLines; category: ForwardSpinCategory } }>();
  $: label = (key: Parameters<typeof workspaceMessage>[1]) => workspaceMessage(language, key);
</script>

<div class="workspace-field-grid">
  <label class="workspace-field">
    <span>{label('spinLines')}</span>
    <select value={lines} on:change={(event) => dispatch('change', {
      lines: event.currentTarget.value as ForwardSpinLines, category
    })}>
      <option value="any">{label('any')}</option>
      {#each [0, 1, 2, 3, 4] as count}
        <option value={String(count)}>{count}</option>
      {/each}
      {#each [1, 2, 3, 4] as count}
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
