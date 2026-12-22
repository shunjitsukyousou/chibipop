<script lang="ts">
  import { onMount, tick } from 'svelte';
  import {
    copyText,
    onTextLines,
    onTextStats,
    textAction,
    textOnTop,
    textPage,
    type PageLine,
    type TextLine,
    type TextStats,
  } from './lib/text-api';

  interface Look {
    size: number;
    vertical: boolean;
    light: boolean;
    onTop: boolean;
  }

  const LOOK_KEY = 'chibipop-text-look';
  const KEPT_LINES = 2000;

  function savedLook(): Look {
    const look = { size: 26, vertical: false, light: false, onTop: false };
    try {
      return { ...look, ...JSON.parse(localStorage.getItem(LOOK_KEY) ?? '{}') };
    } catch {
      return look;
    }
  }

  let look = $state<Look>(savedLook());
  let lines = $state<TextLine[]>([]);
  let stats = $state<TextStats | null>(null);
  let copied = $state<number | null>(null);
  let error = $state('');
  let reader = $state<HTMLElement>();
  let atEnd = true;

  let speed = $derived(
    stats && stats.seconds >= 60 ? Math.round((stats.characters * 3600) / stats.seconds) : null,
  );
  let clock = $derived.by(() => {
    const total = stats?.seconds ?? 0;
    const two = (value: number) => String(value).padStart(2, '0');
    return `${two(Math.floor(total / 3600))}:${two(Math.floor(total / 60) % 60)}:${two(total % 60)}`;
  });

  $effect(() => {
    document.documentElement.classList.toggle('light', look.light);
    try {
      localStorage.setItem(LOOK_KEY, JSON.stringify(look));
    } catch {
      // The page works without saved settings.
    }
  });

  $effect(() => {
    void textOnTop(look.onTop).catch(() => {});
  });

  $effect(() => {
    void look.size;
    void look.vertical;
    void tick().then(() => {
      follow();
      publish();
    });
  });

  function follow() {
    if (!reader || !atEnd) return;
    // Vertical text runs to the left, so its end has a negative position.
    if (look.vertical) reader.scrollLeft = -reader.scrollWidth;
    else reader.scrollTop = reader.scrollHeight;
  }

  function scrolled() {
    if (!reader) return;
    const rest = look.vertical
      ? reader.scrollWidth - reader.clientWidth + reader.scrollLeft
      : reader.scrollHeight - reader.clientHeight - reader.scrollTop;
    atEnd = rest < 40;
    publish();
  }

  let publishing = false;

  /** Sends the place of each visible character, so a lookup needs no OCR. */
  function publish() {
    if (publishing) return;
    publishing = true;
    requestAnimationFrame(() => {
      publishing = false;
      if (!reader) return;
      const scale = window.devicePixelRatio;
      const view = reader.getBoundingClientRect();
      const range = document.createRange();
      const page: PageLine[] = [];
      for (const element of reader.querySelectorAll<HTMLElement>('[data-line]')) {
        const place = element.getBoundingClientRect();
        const hidden =
          place.bottom < view.top ||
          place.top > view.bottom ||
          place.right < view.left ||
          place.left > view.right;
        const node = element.firstChild;
        if (hidden || !node?.textContent) continue;
        const text = node.textContent;
        const boxes: PageLine['boxes'] = [];
        let at = 0;
        for (const character of text) {
          range.setStart(node, at);
          at += character.length;
          range.setEnd(node, at);
          const box = range.getBoundingClientRect();
          boxes.push([
            Math.round(box.left * scale),
            Math.round(box.top * scale),
            Math.round(box.width * scale),
            Math.round(box.height * scale),
          ]);
        }
        page.push({ text, boxes });
      }
      void textPage(page, look.vertical).catch(() => {});
    });
  }

  async function take(all: boolean, added: TextLine[]) {
    if (all) {
      lines = added;
      atEnd = true;
    } else {
      const next = [...lines];
      for (const line of added) {
        if (next.at(-1)?.id === line.id) next[next.length - 1] = line;
        else next.push(line);
      }
      lines = next.slice(-KEPT_LINES);
    }
    await tick();
    follow();
    publish();
  }

  async function run(work: Promise<void>) {
    error = '';
    try {
      await work;
      return true;
    } catch (e) {
      error = String(e);
      return false;
    }
  }

  async function copy(line: TextLine) {
    if (!(await run(copyText(line.text)))) return;
    copied = line.id;
    setTimeout(() => (copied = null), 1200);
  }

  function gameName(path: string): string {
    return (path.split('\\').pop() ?? path).replace(/\.exe$/i, '');
  }

  onMount(() => {
    const stops = [onTextLines((all, added) => void take(all, added)), onTextStats((now) => (stats = now))];
    void Promise.all(stops).then(() => run(textAction('ready')));
    window.addEventListener('resize', publish);
    void document.fonts.ready.then(publish);
    return () => {
      window.removeEventListener('resize', publish);
      for (const stop of stops) void stop.then((off) => off());
    };
  });
</script>

<div class="page">
  <header>
    <span class="game">{stats?.game ? gameName(stats.game) : 'Game text'}</span>
    <div class="bar">
      <span title="Reading time. A long pause does not count.">{clock}</span>
      {#if speed !== null}
        <span title="Characters per hour">{speed.toLocaleString()}/h</span>
      {/if}
      <span class="count" title="Characters read">{(stats?.characters ?? 0).toLocaleString()} chars</span>
      {#if stats?.tracker === 'sent'}
        <span class="sent" title="Added to your play session. Log it in NihongoTracker.">Tracker ✓</span>
      {:else if stats?.tracker === 'offline'}
        <span class="late" title="NihongoTracker is not running">Tracker off</span>
      {/if}
      <i></i>
      <button type="button" aria-label="Smaller text" onclick={() => (look.size = Math.max(14, look.size - 2))}>A−</button>
      <button type="button" aria-label="Larger text" onclick={() => (look.size = Math.min(60, look.size + 2))}>A+</button>
      <button type="button" aria-pressed={look.vertical} onclick={() => ((look.vertical = !look.vertical), (atEnd = true))}>Vertical</button>
      <button type="button" aria-pressed={look.onTop} onclick={() => (look.onTop = !look.onTop)}>On top</button>
      <button type="button" onclick={() => (look.light = !look.light)}>{look.light ? 'Dark' : 'Light'}</button>
      <button type="button" title="Removes the lines and starts the count again. NihongoTracker keeps its count." onclick={() => run(textAction('clear'))}>Clear</button>
    </div>
  </header>

  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}

  <main
    bind:this={reader}
    onscroll={scrolled}
    class:vertical={look.vertical}
    style:font-size="{look.size}px"
    lang={stats?.chinese ? 'zh-CN' : 'ja'}
  >
    {#each lines as line, i (line.id)}
      <div class="line" class:latest={i === lines.length - 1}>
        <p data-line>{line.text}</p>
        <button type="button" class="copy" onclick={() => copy(line)}>{copied === line.id ? 'Copied' : 'Copy'}</button>
      </div>
    {:else}
      <div class="empty">
        <strong>The text of your game appears here</strong>
        <span>Open Settings, then Game Text, and hook a game. Then look up any word on this page.</span>
      </div>
    {/each}
  </main>
</div>

<style>
  :global(html.light) {
    color-scheme: light;
    --bg-app: #f7f9fc;
    --bg-surface: #ffffff;
    --bg-surface-alt: #e9eef6;
    --border-subtle: #dbe2ec;
    --text-primary: #17202e;
    --text-secondary: #4d5a6d;
    --text-muted: #66738a;
    --accent: #2f6fe4;
    --accent-soft: rgba(47, 111, 228, 0.12);
    --ok: #1d8a4e;
    --warn: #996500;
    --danger: #c62828;
  }

  .page {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-app);
  }

  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 10px 14px;
  }

  .game {
    overflow: hidden;
    max-width: 200px;
    color: var(--text-secondary);
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 12px;
    padding: 5px 12px;
    border: 1px solid var(--border-subtle);
    border-radius: 10px;
    background: var(--bg-surface);
    font-variant-numeric: tabular-nums;
  }

  .bar i {
    width: 1px;
    height: 16px;
    background: var(--border-subtle);
  }

  .count {
    font-weight: 600;
  }

  .sent {
    color: var(--ok);
  }

  .late {
    color: var(--warn);
  }

  .bar button,
  .copy {
    padding: 3px 7px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    cursor: pointer;
  }

  .bar button {
    margin: 0 -8px 0 0;
  }

  .bar button:hover,
  .copy:hover {
    background: var(--bg-surface-alt);
    color: var(--text-primary);
  }

  .bar button[aria-pressed='true'] {
    background: var(--accent-soft);
    color: var(--accent);
  }

  .error {
    margin: 0 14px 8px;
    color: var(--danger);
  }

  main {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 8px 22px 40px;
    font-family: 'Noto Sans JP', 'Yu Gothic UI', 'Yu Gothic', Meiryo, sans-serif;
    line-height: 1.7;
    user-select: text;
  }

  main:lang(zh) {
    font-family: 'Noto Sans SC', 'Microsoft YaHei UI', 'Microsoft YaHei', sans-serif;
  }

  main.vertical {
    padding: 14px 22px 14px 40px;
    writing-mode: vertical-rl;
  }

  .line {
    position: relative;
    margin-block-end: 0.7em;
    color: var(--text-secondary);
  }

  .line.latest {
    color: var(--text-primary);
  }

  .line p {
    margin: 0;
    white-space: pre-wrap;
  }

  .copy {
    position: absolute;
    top: 4px;
    right: 0;
    background: var(--bg-surface-alt);
    font-family: var(--font-sans);
    font-size: 12px;
    line-height: 1.4;
    opacity: 0;
    writing-mode: horizontal-tb;
  }

  .line p {
    padding-inline-end: 56px;
  }

  .line:hover .copy,
  .copy:focus-visible {
    opacity: 1;
  }

  .empty {
    display: flex;
    flex-direction: column;
    gap: 6px;
    align-items: center;
    justify-content: center;
    height: 100%;
    color: var(--text-secondary);
    font-family: var(--font-sans);
    font-size: 14px;
    text-align: center;
    writing-mode: horizontal-tb;
  }

  .empty strong {
    color: var(--text-primary);
    font-size: 16px;
  }
</style>
