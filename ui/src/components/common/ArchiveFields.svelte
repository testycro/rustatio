<script>
  import { t } from '$lib/i18n/index.js';
  import { getRunMode } from '$lib/api.js';
  import { FolderOpen } from '@lucide/svelte';
  import FolderBrowser from '../grid/FolderBrowser.svelte';

  // Checkbox and folder of an archive of the torrent files. `onchange` gets both values.
  let {
    idPrefix = 'archive',
    enabled = $bindable(false),
    dir = $bindable(''),
    disabled = false,
    label = t('Also archive the torrent file (if it exists)'),
    // Shown while no folder is chosen
    emptyHint = '',
    class: className = '',
    onchange,
  } = $props();

  const runMode = getRunMode();
  // Browser-only (WASM) mode has no torrent files on disk
  const supported = runMode !== 'wasm';

  let browserOpen = $state(false);
  let browseError = $state('');

  function setDir(path) {
    dir = path;
    onchange?.({ enabled, dir });
  }

  async function browse() {
    browseError = '';
    if (runMode !== 'desktop') {
      // Server mode: browse the folders of the server
      browserOpen = true;
      return;
    }
    try {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const selected = await open({
        directory: true,
        multiple: false,
        defaultPath: dir.trim() || undefined,
      });
      const value = Array.isArray(selected) ? selected[0] : selected;
      if (value) setDir(String(value));
    } catch (e) {
      console.error('Failed to pick archive folder:', e);
      browseError = e?.message || t('Failed to open the folder picker');
    }
  }
</script>

{#if supported}
  <div class="space-y-1.5 {className}">
    <label class="flex cursor-pointer items-center gap-2">
      <input
        id="{idPrefix}-enabled"
        type="checkbox"
        bind:checked={enabled}
        {disabled}
        onchange={() => onchange?.({ enabled, dir })}
        class="h-3.5 w-3.5 cursor-pointer rounded-none border-input accent-primary"
      />
      <span class="text-xs text-foreground">
        {label}
      </span>
    </label>

    {#if enabled}
      <div class="flex gap-1.5">
        <input
          id="{idPrefix}-dir"
          type="text"
          bind:value={dir}
          {disabled}
          oninput={() => onchange?.({ enabled, dir })}
          placeholder={t('Archive folder, e.g. /data/archive')}
          aria-label={t('Archive folder')}
          aria-invalid={!dir.trim()}
          spellcheck="false"
          autocomplete="off"
          class="min-w-0 flex-1 border border-border bg-background px-2 py-1 text-xs text-foreground outline-none focus:border-primary"
        />
        <button
          type="button"
          onclick={browse}
          {disabled}
          class="inline-flex shrink-0 cursor-pointer items-center gap-1 border border-border px-2 py-1 text-[0.6875rem] font-medium text-foreground transition-colors hover:bg-muted disabled:cursor-not-allowed disabled:opacity-50"
          title={t('Browse for the archive folder')}
        >
          <FolderOpen size={12} />
          {t('Browse')}
        </button>
      </div>
      {#if browseError}
        <p class="text-[0.6875rem] leading-4 text-stat-danger">{browseError}</p>
      {/if}
      {#if emptyHint && !dir.trim()}
        <p class="text-[0.6875rem] leading-4 text-stat-danger">{emptyHint}</p>
      {/if}
      <p class="text-[0.6875rem] leading-4 text-muted-foreground">
        {t(
          'Absolute path, outside the watch folder. Only torrents loaded from the watch folder have a file to archive.'
        )}
      </p>
    {/if}
  </div>
{/if}

{#if supported && runMode !== 'desktop'}
  <FolderBrowser bind:isOpen={browserOpen} onSelect={setDir} startPath={dir} />
{/if}
