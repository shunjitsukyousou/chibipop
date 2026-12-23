<script lang="ts">
  import type { RecommendedDto, RecommendedProgressEvent } from '../types';

  interface Props {
    recommended: RecommendedDto[];
    chinese: boolean;
    progress: Record<string, RecommendedProgressEvent>;
    downloading: boolean;
    busy: boolean;
    onDownload: () => void;
  }

  let { recommended, chinese, progress, downloading, busy, onDownload }: Props = $props();

  let missing = $derived(recommended.filter((item) => !item.installed));

  let buttonLabel = $derived(
    downloading
      ? 'Downloading...'
      : missing.length === recommended.length
        ? 'Download all'
        : `Download missing (${missing.length})`,
  );

  function megabytes(bytes: number): string {
    return (bytes / 1_000_000).toFixed(1);
  }

  function status(item: RecommendedDto): string {
    if (item.installed) return 'Installed';
    const event = progress[item.id];
    if (!event) return 'Not installed';
    if (event.phase === 'waiting') return 'Waiting';
    if (event.phase === 'downloaded') return 'Downloaded';
    if (event.phase === 'failed') return `Failed: ${event.error ?? 'unknown error'}`;
    return event.total
      ? `${megabytes(event.received)} of ${megabytes(event.total)} MB`
      : `${megabytes(event.received)} MB`;
  }
</script>

{#if downloading || missing.length > 0}
  <div class="recommended-dictionaries">
    <div class="recommended-header">
      <div>
        <strong>Recommended dictionaries</strong>
        <p class="section-subtitle">
          {chinese ? 'Chinese' : 'Japanese'} dictionaries, downloaded from their publishers. Installed ones are skipped.
        </p>
      </div>
      <button type="button" class="primary" disabled={busy || downloading} onclick={onDownload}>
        {buttonLabel}
      </button>
    </div>
    <ul class="recommended-list">
      {#each recommended as item (item.id)}
        <li>
          <span>
            <a href={item.url} target="_blank" rel="noreferrer">{item.name}</a>
            <span class="recommended-description">{item.description}</span>
          </span>
          <span
            class="recommended-status"
            class:error={!item.installed && progress[item.id]?.phase === 'failed'}
          >
            {status(item)}
          </span>
        </li>
      {/each}
    </ul>
  </div>
{/if}
