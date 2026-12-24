<script lang="ts">
  import { clearFrequentWords, forgetFrequentWord, frequentWords, searchDictionary } from '../api';
  import PopupCardView from '../components/PopupCardView.svelte';
  import type { FrequentWordDto, ResolvedConfig, SearchCardDto } from '../types';

  interface Props {
    cfg: ResolvedConfig;
    themeName: string;
    language: string;
    customCss?: string;
    customHtml?: string;
    customJs?: string;
    ankiEnabled?: boolean;
    overriddenFields: string[];
    onResetOverride: (field: string) => void;
    onDirty: () => void;
  }

  let {
    cfg,
    themeName,
    language,
    customCss = '',
    customHtml = '',
    customJs = '',
    ankiEnabled = false,
    overriddenFields,
    onResetOverride,
    onDirty,
  }: Props = $props();

  let minDays = $state(3);
  let words = $state<FrequentWordDto[]>([]);
  let ankiError = $state<string | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let confirmClear = $state(false);
  let openKey = $state<string | null>(null);
  let cards = $state<SearchCardDto[]>([]);
  let listSeq = 0;
  let cardSeq = 0;

  const keyOf = (word: FrequentWordDto) => `${word.expression}\u0000${word.reading}`;

  async function refresh(days: number) {
    const seq = ++listSeq;
    loading = true;
    try {
      const result = await frequentWords(days);
      if (seq !== listSeq) return;
      words = result.words;
      ankiError = result.anki_error;
      error = null;
    } catch (err) {
      if (seq === listSeq) error = String(err);
    } finally {
      if (seq === listSeq) loading = false;
    }
  }

  $effect(() => {
    void refresh(minDays);
  });

  async function toggleWord(word: FrequentWordDto) {
    const seq = ++cardSeq;
    const key = keyOf(word);
    cards = [];
    if (openKey === key) {
      openKey = null;
      return;
    }
    openKey = key;
    try {
      const result = await searchDictionary(word.expression);
      if (seq !== cardSeq) return;
      if (result.error) throw new Error(result.error);
      const same = result.cards.filter((card) => card.expression === word.expression);
      const exact = same.filter((card) => (card.reading ?? '') === word.reading);
      cards = exact.length > 0 ? exact : same;
      error = null;
    } catch (err) {
      if (seq === cardSeq) error = String(err);
    }
  }

  async function removeWord(word: FrequentWordDto) {
    try {
      await forgetFrequentWord(word.expression, word.reading);
      words = words.filter((item) => keyOf(item) !== keyOf(word));
    } catch (err) {
      error = String(err);
    }
  }

  async function clearAll() {
    if (!confirmClear) {
      confirmClear = true;
      return;
    }
    confirmClear = false;
    try {
      await clearFrequentWords();
      await refresh(minDays);
    } catch (err) {
      error = String(err);
    }
  }
</script>

<section class="section-card">
  <div class="field-row">
    <div class="field-label">
      <div class="field-label-main">
        <span>Count the words that I look up</span>
        {#if overriddenFields.includes('popup.count_lookups')}
          <span class="override-badge">
            Override
            <button type="button" class="override-reset" onclick={() => onResetOverride('popup.count_lookups')}>Reset</button>
          </span>
        {/if}
      </div>
      <div class="field-help">
        Saves each word and its sentence on this computer. A word counts once a day, after its popup stays open for one second.
      </div>
    </div>
    <div class="field-control">
      <label class="toggle-switch">
        <input type="checkbox" bind:checked={cfg.popup.count_lookups} onchange={onDirty} />
        <span class="toggle-slider"></span>
      </label>
    </div>
  </div>

  <div class="field-row">
    <div class="field-label">
      <div class="field-label-main"><span>Show words looked up on at least</span></div>
    </div>
    <div class="field-control">
      <select bind:value={minDays}>
        {#each [1, 2, 3, 5, 10] as days (days)}
          <option value={days}>{days} {days === 1 ? 'day' : 'days'}</option>
        {/each}
      </select>
      <button type="button" disabled={loading} onclick={() => refresh(minDays)}>Refresh</button>
      <button type="button" onclick={clearAll} onblur={() => (confirmClear = false)}>
        {confirmClear ? 'Delete all counts?' : 'Clear all'}
      </button>
    </div>
  </div>
</section>

{#if error}
  <div class="banner error"><span>{error}</span></div>
{/if}
{#if ankiError}
  <div class="banner error"><span>Words already in Anki are not hidden: {ankiError}</span></div>
{/if}

{#if words.length === 0}
  <section class="section-card empty-state">
    {loading ? 'Loading...' : 'No words to show yet.'}
  </section>
{:else}
  <section class="section-card">
    {#each words as word (keyOf(word))}
      <div class="word-row">
        <button type="button" class="word-open" aria-expanded={openKey === keyOf(word)} onclick={() => toggleWord(word)}>
          <strong lang="ja">{word.expression}</strong>
          {#if word.reading && word.reading !== word.expression}<span lang="ja">{word.reading}</span>{/if}
          <span class="word-days">{word.days} {word.days === 1 ? 'day' : 'days'}</span>
          <span class="word-sentence" lang="ja">{word.sentence}</span>
        </button>
        <button type="button" onclick={() => removeWord(word)}>Remove</button>
      </div>
      {#if openKey === keyOf(word)}
        {#each cards as card, idx (idx)}
          <PopupCardView
            {card}
            {themeName}
            {language}
            {customCss}
            {customHtml}
            {customJs}
            {ankiEnabled}
            sentence={word.sentence || null}
          />
        {/each}
      {/if}
    {/each}
  </section>
{/if}

<style>
  .word-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 0;
  }

  .word-open {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: baseline;
    gap: 10px;
    text-align: left;
  }

  .word-days {
    font-size: 11.5px;
    color: var(--text-muted);
    white-space: nowrap;
  }

  .word-sentence {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-secondary);
  }

  .empty-state {
    color: var(--text-muted);
    text-align: center;
    padding: 24px 16px;
  }
</style>
