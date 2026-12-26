<script>
  import { untrack } from 'svelte';
  import { api, getRunMode } from '$lib/api.js';
  import { t, tn } from '$lib/i18n/index.js';
  import { instances, instanceActions } from '$lib/core/instanceStore.js';
  import { gridActions } from '$lib/grid/gridStore.js';
  import { trackerUrls, parseTrackerLines } from '$lib/grid/trackers.js';
  import { get } from 'svelte/store';
  import BaseModal from '../common/BaseModal.svelte';
  import Button from '$lib/components/ui/button.svelte';
  import Checkbox from '$lib/components/ui/checkbox.svelte';
  import Input from '$lib/components/ui/input.svelte';
  import Label from '$lib/components/ui/label.svelte';
  import { X } from '@lucide/svelte';

  let { isOpen = $bindable(false), ids = [] } = $props();

  // The instances are those of when the dialog opened, whatever is selected or deleted meanwhile
  let targets = $state.raw([]);
  let single = $derived(targets.length === 1);
  let updateFiles = $state(false);
  // The browser version has no watch folder
  let hasFiles = $derived(getRunMode() !== 'wasm');
  let text = $state('');
  let find = $state('');
  let replace = $state('');
  let loading = $state(false);
  let saving = $state(false);
  let error = $state('');
  let result = $state('');

  const stored = id => get(instances).find(instance => String(instance.id) === String(id));

  async function load() {
    targets = [...ids];
    updateFiles = false;
    error = '';
    result = '';
    find = '';
    replace = '';
    text = '';
    loading = single;
    if (!single) return;
    // The dialog may be opened on another instance before the answer
    const opened = targets;
    try {
      // In the browser version, a torrent restored but not started yet is only in the store
      const torrent = await api.getInstanceTorrent(targets[0]).catch(e => {
        const kept = stored(targets[0])?.torrent;
        if (!kept) throw e;
        return kept;
      });
      if (opened === targets) text = trackerUrls(torrent).join('\n');
    } catch (e) {
      if (opened === targets) error = e?.message || String(e);
    } finally {
      if (opened === targets) loading = false;
    }
  }

  // The detail page and the session keep their own copy of the torrent
  async function refresh(changed, fallback) {
    const summaries = await Promise.all(
      changed
        .filter(id => stored(id)?.torrent)
        .map(async id => [id, await api.getInstanceSummary(id).catch(() => fallback)])
    );
    for (const [id, fresh] of summaries) {
      const instance = stored(id);
      if (!fresh || !instance?.torrent) continue;
      instanceActions.updateInstance(instance.id, {
        torrent: {
          ...instance.torrent,
          announce: fresh.announce,
          announce_list: fresh.announce_list ?? null,
        },
      });
    }
    await gridActions.fetchSummaries();
  }

  async function saveList() {
    const urls = parseTrackerLines(text);
    if (!urls.length) {
      error = t('Enter at least one tracker URL.');
      return;
    }
    const response = await api.setInstanceTrackers(targets[0], urls, updateFiles);
    await refresh(targets, {
      announce: urls[0],
      announce_list: urls.length > 1 ? urls.map(url => [url]) : null,
    });
    if (!updateFiles || response.files > 0) {
      isOpen = false;
      return;
    }
    result = t('Trackers changed.');
    error = fileError(response) || t('No torrent file of this instance in the watch folder.');
  }

  function fileError(response) {
    const [first] = response.file_errors ?? [];
    return first ? t('Torrent file not changed: {error}', { error: first }) : '';
  }

  async function replaceAll() {
    // A space pasted with the text would match nothing
    const wanted = find.trim();
    if (!wanted) {
      error = t('Enter the text to replace.');
      return;
    }
    const response = await api.gridReplaceTracker(targets, wanted, replace.trim(), updateFiles);
    await refresh(response.succeeded.map(String));
    error = response.failed[0]?.error || fileError(response);
    result = tn('{count} instance changed.|{count} instances changed.', response.succeeded.length);
    if (updateFiles) {
      result += ` ${tn('{count} torrent file changed.|{count} torrent files changed.', response.files)}`;
    }
  }

  async function submit(event) {
    event.preventDefault();
    error = '';
    result = '';
    saving = true;
    try {
      await (single ? saveList() : replaceAll());
    } catch (e) {
      error = e?.message || String(e);
    } finally {
      saving = false;
    }
  }

  $effect(() => {
    if (isOpen) untrack(load);
  });
</script>

{#if isOpen}
  <BaseModal bind:open={isOpen} titleId="tracker-edit-title" maxWidthClass="max-w-2xl">
    <form onsubmit={submit}>
      <div class="flex items-center justify-between border-b border-border p-4">
        <h2
          id="tracker-edit-title"
          class="text-xs font-semibold uppercase tracking-wider text-foreground"
        >
          {t('Edit trackers')}
        </h2>
        <button
          type="button"
          onclick={() => (isOpen = false)}
          class="cursor-pointer rounded border-0 bg-transparent p-1 hover:bg-muted"
          aria-label={t('Close')}
        >
          <X size={18} class="text-muted-foreground" />
        </button>
      </div>

      <div class="space-y-3 p-4">
        {#if single}
          <Label for="tracker-list">{t('Tracker URLs, one per line')}</Label>
          <textarea
            id="tracker-list"
            bind:value={text}
            disabled={loading}
            rows="6"
            spellcheck="false"
            class="w-full border border-input bg-background px-2.5 py-2 font-mono text-xs text-foreground focus:border-ring focus:outline-none"
          ></textarea>
          <p class="text-xs text-muted-foreground">
            {t('Only the first URL is used for announces.')}
          </p>
        {:else}
          <p class="text-xs text-muted-foreground">
            {tn(
              'Replace a part of the tracker URLs of {count} selected instance, such as a passkey.|Replace a part of the tracker URLs of {count} selected instances, such as a passkey.',
              targets.length
            )}
          </p>
          <Label for="tracker-find">{t('Text to find')}</Label>
          <Input id="tracker-find" bind:value={find} spellcheck="false" />
          <Label for="tracker-replace">{t('Replace with')}</Label>
          <Input id="tracker-replace" bind:value={replace} spellcheck="false" />
        {/if}

        <p class="text-xs text-muted-foreground">
          {t('Used from the next planned announce: nothing is sent to the trackers now.')}
        </p>

        {#if hasFiles}
          <label class="flex cursor-pointer items-center gap-2 text-xs text-foreground">
            <Checkbox
              id="tracker-files"
              checked={updateFiles}
              onchange={checked => (updateFiles = checked)}
            />
            {t('Also change the torrent file, if it is in the watch folder')}
          </label>
        {/if}

        <div aria-live="polite">
          {#if error}
            <p class="text-xs text-destructive">{error}</p>
          {/if}
          {#if result}
            <p class="text-xs text-foreground">{result}</p>
          {/if}
        </div>
      </div>

      <div class="flex justify-end gap-2 border-t border-border p-3">
        <Button type="button" variant="outline" onclick={() => (isOpen = false)}>
          {#snippet children()}{t('Close')}{/snippet}
        </Button>
        <Button type="submit" disabled={loading || saving}>
          {#snippet children()}{t('Apply')}{/snippet}
        </Button>
      </div>
    </form>
  </BaseModal>
{/if}
