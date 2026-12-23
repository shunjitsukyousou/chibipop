<script lang="ts">
  interface Props {
    chinese: boolean;
    busy: boolean;
    onChange: (chinese: boolean) => void;
  }

  let { chinese, busy, onChange }: Props = $props();
</script>

<div class="language-toggle" role="group" aria-label="Dictionary language">
  {#each [{ label: 'Japanese', value: false }, { label: 'Chinese', value: true }] as item (item.label)}
    <button
      type="button"
      class:active={chinese === item.value}
      aria-pressed={chinese === item.value}
      disabled={busy}
      onclick={() => {
        if (chinese !== item.value) onChange(item.value);
      }}
    >
      {item.label}
    </button>
  {/each}
</div>

<style>
  .language-toggle {
    display: inline-flex;
    gap: 2px;
    margin-bottom: 10px;
    padding: 2px;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
  }

  .language-toggle button {
    padding: 4px 14px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--text-secondary);
    font-weight: 600;
  }

  .language-toggle button.active {
    background: var(--accent);
    color: #fff;
  }
</style>
