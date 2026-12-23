<script lang="ts">
  import { onMount } from 'svelte';
  import {
    hookAction,
    hookStatus,
    installHookFiles,
    listOpenApps,
    onHookDownload,
    onHookStatus,
    openHookDownload,
    pickHookFolder,
  } from '../api';
  import { textAction } from '../text-api';
  import type { HookAction, HookStatus, OpenAppDto, RecommendedProgressEvent } from '../types';

  let status = $state<HookStatus | null>(null);
  let openApps = $state<OpenAppDto[]>([]);
  let picked = $state('');
  let error = $state('');
  let showStreams = $state(false);
  let download = $state<RecommendedProgressEvent | null>(null);

  let downloading = $derived(download?.phase === 'downloading');

  let choices = $derived(openApps.filter((app) => app.path !== status?.game));
  let gameName = $derived(status?.game ? fileName(status.game) : '');
  let boxed = $derived(status?.games.some((game) => game.path === status?.game && game.boxed) ?? false);
  let streams = $derived((status?.candidates ?? []).filter((stream) => stream.sample));

  function fileName(path: string): string {
    return path.split('\\').pop() || path;
  }

  function headline(now: HookStatus): string {
    switch (now.phase) {
      case 'starting':
        return `Connecting to ${gameName}`;
      case 'choosing':
        return `Looking for the text of ${gameName}`;
      case 'reading':
        return `Reading ${gameName}`;
      case 'not-found':
        return `No matching text in ${gameName}`;
      case 'failed':
        return 'The game could not be hooked';
      default:
        return 'No game is hooked';
    }
  }

  function detail(now: HookStatus): string {
    switch (now.phase) {
      case 'starting':
        return 'This takes a few seconds.';
      case 'choosing':
        return 'Go back to the game and advance the dialogue a few lines.';
      case 'reading':
        return 'Lookups in this game use its own text, without OCR mistakes.';
      case 'not-found':
        return boxed
          ? 'Lookups use OCR, and the text box counts what you read.'
          : 'Lookups use OCR. If a line below matches the game, choose it. If not, draw a box around the text to count what you read.';
      case 'failed':
        return `${now.message}. Lookups use OCR.`;
      default:
        return 'Pick a game below. chibipop hooks it again each time you play.';
    }
  }

  function trackerHelp(now: HookStatus): string {
    switch (now.tracker) {
      case 'sent':
        return 'Added to your play session. Log or discard it on the NihongoTracker dashboard.';
      case 'waiting':
        return 'The count goes to your play session as you read.';
      case 'unlinked':
        return 'NihongoTracker does not track this game yet. Link the game there once.';
      case 'offline':
        return 'NihongoTracker is not running. Start it within 10 minutes to keep the count.';
      default:
        return 'Adds the count to your play session. Nothing is logged until you log it there.';
    }
  }

  async function run(work: () => Promise<unknown>) {
    error = '';
    try {
      await work();
    } catch (e) {
      error = String(e);
    }
  }

  function megabytes(bytes: number): string {
    return (bytes / 1_000_000).toFixed(1);
  }

  function downloadLabel(event: RecommendedProgressEvent): string {
    if (event.total && event.received >= event.total) return 'Checking the files...';
    return event.total
      ? `Downloading ${megabytes(event.received)} of ${megabytes(event.total)} MB`
      : 'Downloading...';
  }

  // The progress event reports a failure, also after a change of tab.
  function installFiles() {
    error = '';
    installHookFiles().catch((e) => {
      if (!download) error = String(e);
    });
  }

  const act = (action: HookAction) => run(() => hookAction(action));

  async function refresh() {
    openApps = await listOpenApps().catch(() => []);
  }

  onMount(() => {
    refresh();
    hookStatus()
      .then((now) => (status ??= now))
      .catch(() => {});
    const stop = onHookStatus((now) => (status = now));
    const stopDownload = onHookDownload((event) => (download = event));
    return () => {
      stop.then((off) => off());
      stopDownload.then((off) => off());
    };
  });
</script>

{#if status && !status.files_ready}
  <section class="section-card">
    <h2 class="section-title">Set up once</h2>
    <p class="setup">
      Reading text straight from a game needs the LunaHook files from LunaTranslator. chibipop can
      download LunaTranslator from GitHub (67 MB) and keep only these files. If you already have
      LunaTranslator, choose its folder.
    </p>
    <div class="actions">
      <button type="button" class="primary" disabled={downloading} onclick={installFiles}>
        {downloading ? 'Downloading...' : 'Download and set up'}
      </button>
      <button type="button" disabled={downloading} onclick={() => run(pickHookFolder)}>
        Choose LunaTranslator folder
      </button>
      {#if download?.phase === 'failed'}
        <button type="button" onclick={() => run(openHookDownload)}>Open download page</button>
      {/if}
    </div>
    {#if download && downloading}
      <p class="field-help" role="status">{downloadLabel(download)}</p>
    {:else if download?.phase === 'failed'}
      <div class="inline-note" role="alert">{download.error}</div>
    {/if}
  </section>
{/if}

<section class="section-card">
  <h2 class="section-title">Current game</h2>
  {#if status}
    <div class="field-row">
      <div class="field-label">
        <div class="field-label-main">
          <span class="dot {status.phase}"></span><span>{headline(status)}</span>
        </div>
        <div class="field-help">{detail(status)}</div>
      </div>
    </div>
    {#if status.phase === 'reading' && status.line}
      <p class="line">{status.line}</p>
    {/if}
    {#if status.phase === 'reading' || status.phase === 'choosing'}
      <button type="button" class="spaced" onclick={() => (showStreams = !showStreams)}>
        {showStreams ? 'Hide other text' : 'Wrong text?'}
      </button>
    {/if}
    {#if status.phase === 'not-found' || (showStreams && status.game)}
      <p class="setup">Choose the line that matches the dialogue in the game.</p>
      {#each streams as stream (stream.id)}
        <div class="field-row">
          <div class="field-label sample">{stream.sample}</div>
          <div class="field-control">
            {#if stream.chosen}
              <span class="field-help">In use</span>
            {:else}
              <button type="button" onclick={() => act({ kind: 'choose', id: stream.id })}>Use this</button>
            {/if}
          </div>
        </div>
      {:else}
        <p class="field-help">No text yet. Advance the dialogue in the game.</p>
      {/each}
      <div class="actions spaced">
        <button type="button" onclick={() => act({ kind: 'search_again' })}>Search again</button>
        {#if status.game && !boxed}
          <button
            type="button"
            class="primary"
            onclick={() => act({ kind: 'draw_box', path: status!.game! })}
          >
            Draw text box
          </button>
        {/if}
      </div>
    {/if}
  {:else}
    <p class="field-help">Start chibipop to hook a game.</p>
  {/if}

  <div class="field-row">
    <div class="field-label">
      <div class="field-label-main"><span>Hook a game</span></div>
      <div class="field-help">Start the game first. You can also give "Hook this game" a shortcut.</div>
    </div>
    <div class="field-control">
      <select aria-label="Open programs" bind:value={picked} onfocus={refresh}>
        <option value="">Choose an open program</option>
        {#each choices as app (app.path)}
          <option value={app.path}>{app.title} ({app.name})</option>
        {/each}
      </select>
      <button
        type="button"
        class="primary"
        disabled={!picked || !status?.files_ready}
        onclick={() => act({ kind: 'start', path: picked })}
      >
        Hook
      </button>
      <button
        type="button"
        disabled={!picked}
        title="Reads a box that you draw. Nothing is loaded into the game."
        onclick={() => act({ kind: 'draw_box', path: picked })}
      >
        Use OCR only
      </button>
    </div>
  </div>
  {#if error}
    <div class="inline-note" role="alert">{error}</div>
  {/if}
</section>

{#if status}
  <section class="section-card">
    <h2 class="section-title">Text window</h2>
    <div class="field-row">
      <div class="field-label">
        <div class="field-label-main"><span>Open with a game</span></div>
        <div class="field-help">
          Shows each line of the game with your count and speed. Look up words there without OCR.
        </div>
      </div>
      <div class="field-control">
        <button type="button" onclick={() => run(() => textAction('open'))}>Open now</button>
        <label class="toggle-switch">
          <input
            type="checkbox"
            aria-label="Open with a game"
            checked={status.opens_window}
            onchange={(e) => {
              const on = e.currentTarget.checked;
              void run(() => textAction(on ? 'open-with-games' : 'stay-closed'));
            }}
          />
          <span class="toggle-slider"></span>
        </label>
      </div>
    </div>
  </section>

  <section class="section-card">
    <h2 class="section-title">Characters read</h2>
    <div class="field-row">
      <div class="field-label">
        {#if status.counted}
          <div class="count">{status.characters.toLocaleString()}</div>
          <div class="field-help">
            In {fileName(status.counted)}. Repeated and skipped lines do not count.
          </div>
        {:else}
          <div class="field-help">The count starts when chibipop reads the text of a game.</div>
        {/if}
      </div>
    </div>
    <div class="field-row">
      <div class="field-label">
        <div class="field-label-main"><span>Send to NihongoTracker</span></div>
        <div class="field-help">{trackerHelp(status)}</div>
      </div>
      <div class="field-control">
        <label class="toggle-switch">
          <input
            type="checkbox"
            aria-label="Send to NihongoTracker"
            checked={status.tracker !== 'off'}
            onchange={(e) => act({ kind: 'tracker', on: e.currentTarget.checked })}
          />
          <span class="toggle-slider"></span>
        </label>
      </div>
    </div>
  </section>
{/if}

{#if status && status.games.length > 0}
  <section class="section-card">
    <h2 class="section-title">Remembered games</h2>
    {#each status.games as { path, boxed, ocr_only } (path)}
      <div class="field-row">
        <div class="field-label">
          <div class="field-label-main"><span>{fileName(path)}</span></div>
          <div class="field-help">{path}{ocr_only ? ' (OCR only)' : ''}</div>
        </div>
        <div class="field-control">
          <button type="button" onclick={() => act({ kind: 'draw_box', path })}>
            {boxed ? 'Redraw text box' : 'Draw text box'}
          </button>
          <button type="button" onclick={() => act({ kind: 'forget', path })}>Forget</button>
        </div>
      </div>
    {/each}
  </section>
{/if}

{#if status?.files_ready}
  <section class="section-card">
    <div class="field-row">
      <div class="field-label">
        <div class="field-label-main"><span>LunaHook files</span></div>
        <div class="field-help">{status.folder || 'Beside chibipop.exe'}</div>
      </div>
      <div class="field-control">
        <button type="button" onclick={() => run(pickHookFolder)}>Change</button>
      </div>
    </div>
  </section>
{/if}

<style>
  .setup {
    margin: 0 0 12px;
    font-size: 13px;
    color: var(--text-secondary);
  }

  .actions {
    display: flex;
    gap: 8px;
  }

  .spaced {
    margin: 4px 0 12px;
  }

  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--text-muted);
  }

  .dot.reading {
    background: var(--ok);
  }

  .dot.starting,
  .dot.choosing,
  .dot.not-found {
    background: var(--warn);
  }

  .dot.failed {
    background: var(--danger);
  }

  .line {
    margin: 8px 0 12px;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--bg-surface-alt);
    font-size: 16px;
    line-height: 1.6;
  }

  .count {
    font-size: 24px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  .sample {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
  }

  select {
    max-width: 280px;
  }
</style>
