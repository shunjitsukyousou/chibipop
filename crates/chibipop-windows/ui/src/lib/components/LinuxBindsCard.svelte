<script lang="ts">
  import { linuxBinds } from '../api';
  import { BIND_ACTIONS } from '../layout';
  import { copyText } from '../platform';
  import type { Bind, LinuxBindsDto } from '../types';

  let { binds }: { binds: Bind[] } = $props();

  let info = $state<LinuxBindsDto | null>(null);
  let copied = $state('');
  let request = 0;

  $effect(() => {
    const id = ++request;
    linuxBinds($state.snapshot(binds) as Bind[])
      .then((next) => {
        if (id === request) info = next;
      })
      .catch(() => {
        if (id === request) info = null;
      });
  });

  function label(id: string) {
    const action = binds.find((b) => b.id === id)?.action;
    return BIND_ACTIONS.find((a) => a.value === action)?.label ?? id;
  }

  async function copy(id: string, text: string) {
    copied = (await copyText(text)) ? id : '';
  }
</script>

{#if info && (info.rows.length > 0 || info.capture_rule)}
  <section class="section-card">
    <div class="section-header">
      <div class="section-header-text">
        <h2 class="section-title">Desktop setup ({info.compositor})</h2>
      </div>
    </div>

    {#if info.rows.some((row) => row.snippet)}
      <div class="field-help">{info.help}</div>
    {/if}
    {#each info.rows as row (row.id)}
      <div class="stacked-field snippet">
        <div class="sub-field-label">{label(row.id)}</div>
        {#if row.snippet}
          {@const text = row.snippet}
          <pre>{text}</pre>
          <div>
            <button type="button" onclick={() => copy(row.id, text)}>
              {copied === row.id ? 'Copied' : 'Copy'}
            </button>
          </div>
        {:else}
          <div class="field-help">{row.note}</div>
        {/if}
      </div>
    {/each}

    {#if info.capture_rule}
      {@const rule = info.capture_rule}
      <div class="stacked-field snippet">
        <div class="sub-field-label">{info.capture_text}</div>
        <pre>{rule}</pre>
        <div>
          <button type="button" onclick={() => copy('capture', rule)}>
            {copied === 'capture' ? 'Copied' : 'Copy'}
          </button>
        </div>
      </div>
    {/if}
  </section>
{/if}

<style>
  .snippet {
    margin-top: 12px;
  }

  pre {
    margin: 4px 0;
    padding: 8px 10px;
    overflow-x: auto;
    white-space: pre-wrap;
    word-break: break-word;
    font-size: 12px;
    background: var(--bg-input, rgba(127, 127, 127, 0.12));
    border-radius: 6px;
    user-select: text;
  }
</style>
