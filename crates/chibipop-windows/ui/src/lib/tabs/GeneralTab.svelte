<script lang="ts">
  import { linuxAutostart, linuxSetAutostart } from '../api';
  import { platform } from '../platform';

  interface Props {
    backgroundOnClose: boolean;
    version: string;
    repoUrl: string;
    onChangeBackgroundOnClose: (next: boolean) => void;
    onStatus?: (text: string, isError?: boolean) => void;
  }

  let {
    backgroundOnClose,
    version,
    repoUrl,
    onChangeBackgroundOnClose,
    onStatus,
  }: Props = $props();

  let autostart = $state<boolean | null>(null);

  if (platform.linux) {
    linuxAutostart().then((on) => (autostart = on)).catch(() => {});
  }

  async function changeAutostart(on: boolean) {
    try {
      await linuxSetAutostart(on);
      autostart = on;
      onStatus?.(on ? 'chibipop starts when you log in.' : 'chibipop no longer starts at login.');
    } catch (err) {
      autostart = !on;
      onStatus?.(String(err), true);
    }
  }
</script>

{#if platform.linux}
  {#if autostart !== null}
    <section class="section-card">
      <div class="section-header">
        <div class="section-header-text">
          <h2 class="section-title">Startup</h2>
        </div>
      </div>
      <div class="field-row">
        <div class="field-label">
          <div class="field-label-main"><span>Start chibipop when you log in</span></div>
        </div>
        <div class="field-control">
          <label class="toggle-switch">
            <input
              type="checkbox"
              checked={autostart}
              onchange={(e) => changeAutostart((e.currentTarget as HTMLInputElement).checked)}
            />
            <span class="toggle-slider"></span>
          </label>
        </div>
      </div>
    </section>
  {/if}
{:else}
<section class="section-card">
  <div class="section-header">
    <div class="section-header-text">
      <h2 class="section-title">Window behavior</h2>
    </div>
  </div>

  <div class="field-row">
    <div class="field-label">
      <div class="field-label-main"><span>Close button behavior</span></div>
    </div>
    <div class="field-control">
      <select
        value={backgroundOnClose ? 'tray' : 'exit'}
        onchange={(e) => onChangeBackgroundOnClose((e.currentTarget as HTMLSelectElement).value === 'tray')}
      >
        <option value="exit">Close on exit</option>
        <option value="tray">Minimize to tray</option>
      </select>
    </div>
  </div>
</section>
{/if}

<section class="section-card">
  <div class="section-header">
    <div class="section-header-text">
      <h2 class="section-title">About</h2>
    </div>
  </div>

  <div class="field-grid-2">
    <div class="stacked-field">
      <div class="sub-field-label">Version</div>
      <div><strong>{version}</strong></div>
    </div>

    <div class="stacked-field">
      <div class="sub-field-label">Repository</div>
      <div>
        <a href={repoUrl} target="_blank" rel="noreferrer" style="color:var(--accent-hover);">
          {repoUrl}
        </a>
      </div>
    </div>
  </div>
</section>
