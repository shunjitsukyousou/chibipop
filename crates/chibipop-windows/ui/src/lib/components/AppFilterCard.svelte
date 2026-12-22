<script lang="ts">
  import { listOpenApps } from '../api';
  import type { OpenAppDto, ResolvedConfig } from '../types';

  interface Props {
    cfg: ResolvedConfig;
    onDirty: () => void;
  }

  let { cfg, onDirty }: Props = $props();

  let openApps = $state<OpenAppDto[]>([]);
  let picked = $state('');

  let names = $derived(cfg.application.apps);
  let choices = $derived(
    openApps.filter((app) => !names.some((name) => name.toLowerCase() === app.name.toLowerCase())),
  );

  async function refresh() {
    openApps = await listOpenApps().catch(() => []);
  }

  function toggle(on: boolean) {
    cfg.application['only-in-apps'] = on;
    if (on) refresh();
    onDirty();
  }

  function add() {
    const name = picked.trim();
    picked = '';
    if (!name || names.some((known) => known.toLowerCase() === name.toLowerCase())) return;
    cfg.application.apps = [...names, name];
    onDirty();
  }

  function remove(name: string) {
    cfg.application.apps = names.filter((known) => known !== name);
    onDirty();
  }

  $effect(() => {
    refresh();
  });
</script>

<section class="section-card">
  <div class="section-header">
    <div class="section-header-text">
      <h2 class="section-title">Where to look up</h2>
    </div>
  </div>

  <div class="field-row">
    <div class="field-label">
      <div class="field-label-main"><span>Only in chosen programs</span></div>
      <div class="field-help">chibipop reads the screen only while one of these programs has focus.</div>
    </div>
    <div class="field-control">
      <label class="toggle-switch">
        <input
          type="checkbox"
          checked={cfg.application['only-in-apps']}
          onchange={(e) => toggle((e.currentTarget as HTMLInputElement).checked)}
        />
        <span class="toggle-slider"></span>
      </label>
    </div>
  </div>

  <div class="field-row">
    <div class="field-label">
      <div class="field-label-main"><span>Read web pages without OCR</span></div>
      <div class="field-help">
        In a browser, chibipop reads the real text under the pointer. Pictures still use OCR.
      </div>
    </div>
    <div class="field-control">
      <label class="toggle-switch">
        <input
          type="checkbox"
          aria-label="Read web pages without OCR"
          checked={!cfg.application['browser-ocr']}
          onchange={(e) => {
            cfg.application['browser-ocr'] = !e.currentTarget.checked;
            onDirty();
          }}
        />
        <span class="toggle-slider"></span>
      </label>
    </div>
  </div>

  {#if cfg.application['only-in-apps']}
    {#each names as name (name)}
      <div class="field-row">
        <div class="field-label">
          <div class="field-label-main"><span>{name}</span></div>
        </div>
        <div class="field-control">
          <button type="button" onclick={() => remove(name)}>Remove</button>
        </div>
      </div>
    {/each}

    <div class="field-row">
      <div class="field-label">
        <div class="field-label-main"><span>Add a program</span></div>
        <div class="field-help">Pick an open program, or type a name such as game.exe.</div>
      </div>
      <div class="field-control">
        <input
          type="text"
          list="open-apps"
          placeholder="game.exe"
          bind:value={picked}
          onfocus={refresh}
          onkeydown={(e) => {
            if (e.key === 'Enter') add();
          }}
        />
        <datalist id="open-apps">
          {#each choices as app (app.name)}
            <option value={app.name}>{app.title}</option>
          {/each}
        </datalist>
        <button type="button" onclick={add} disabled={!picked.trim()}>Add</button>
      </div>
    </div>

    {#if names.length === 0}
      <div class="inline-note">No program is chosen yet, so lookup still works everywhere.</div>
    {/if}
  {/if}
</section>
