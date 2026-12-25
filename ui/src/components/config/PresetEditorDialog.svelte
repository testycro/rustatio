<script>
  import { t } from '$lib/i18n/index.js';
  import { untrack } from 'svelte';
  import { X } from '@lucide/svelte';
  import ArchiveFields from '../common/ArchiveFields.svelte';
  import BaseModal from '../common/BaseModal.svelte';
  import { latestVersion } from '$lib/clients/clientCatalog.js';
  import {
    PORT_FIELD,
    PRESET_FIELD_GROUPS,
    buildEditedPreset,
    clientPort,
    createPresetDraft,
    defaultClientName,
    defaultClientShown,
    isFieldVisible,
  } from '$lib/presets/presetEditor.js';

  // Edits a custom preset. `onSave(editedPreset)` stores it (and may throw: the message is shown).
  let {
    open = $bindable(false),
    preset = null,
    definitions = [],
    onSave,
    onClose = () => {},
  } = $props();

  let draft = $state(createPresetDraft(null, []));
  let error = $state('');
  let saving = $state(false);

  $effect(() => {
    if (open && preset) {
      untrack(() => {
        draft = createPresetDraft(preset, definitions);
        error = '';
        saving = false;
      });
    }
  });

  const labelClass = 'mb-1 block text-[0.625rem] uppercase tracking-wider text-muted-foreground';
  const inputClass =
    'h-8 w-full border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none disabled:opacity-50';

  // The saved client may be missing from the list while it is loading
  let clientOptions = $derived(
    definitions.length > 0 || !draft.settings.selectedClient
      ? definitions
      : [{ id: draft.settings.selectedClient, name: draft.settings.selectedClient, versions: [] }]
  );
  // No client: the default client decides the version (shown, not editable)
  let usesDefaultClient = $derived(!draft.settings.selectedClient);
  let defaultName = $derived(defaultClientName(definitions));
  // Empty port: the port of the client (of the default client without client)
  let portPlaceholder = $derived(
    t('Port of the client ({port})', { port: clientPort(draft.settings, definitions) })
  );
  let versionOptions = $derived(
    usesDefaultClient
      ? [draft.settings.selectedClientVersion].filter(Boolean)
      : clientOptions.find(definition => definition.id === draft.settings.selectedClient)
          ?.versions || []
  );

  function handleClientChange() {
    if (!draft.settings.selectedClient) {
      Object.assign(draft.settings, defaultClientShown(definitions));
      return;
    }
    const definition = clientOptions.find(item => item.id === draft.settings.selectedClient);
    draft.settings.selectedClientVersion = definition ? latestVersion(definition) : null;
  }

  function handleLatestChange() {
    if (draft.settings.useLatestClientVersion && !usesDefaultClient) {
      const definition = clientOptions.find(item => item.id === draft.settings.selectedClient);
      draft.settings.selectedClientVersion = definition ? latestVersion(definition) : null;
    }
  }

  function close() {
    open = false;
    onClose();
  }

  async function save() {
    error = '';
    saving = true;
    try {
      const edited = buildEditedPreset(preset, draft, definitions);
      await onSave?.(edited);
      close();
    } catch (err) {
      error = err?.message || String(err);
    } finally {
      saving = false;
    }
  }
</script>

<BaseModal
  bind:open
  {onClose}
  titleId="edit-preset-title"
  maxWidthClass="max-w-xl"
  panelClass="max-h-[85vh] flex flex-col"
  closeOnBackdrop={!saving}
  closeOnEscape={!saving}
>
  <div class="flex items-center justify-between border-b border-border p-4">
    <h3
      id="edit-preset-title"
      class="text-xs font-semibold uppercase tracking-wider text-foreground"
    >
      {t('Edit preset')}
    </h3>
    <button
      type="button"
      onclick={close}
      class="flex h-6 w-6 items-center justify-center p-1 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
      aria-label={t('Close dialog')}
    >
      <X size={18} />
    </button>
  </div>

  <div class="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
    <div>
      <label for="edit-preset-name" class={labelClass}>
        {t('Preset Name')} <span class="text-stat-leecher">*</span>
      </label>
      <input id="edit-preset-name" type="text" bind:value={draft.name} class={inputClass} />
    </div>

    <div>
      <label for="edit-preset-description" class={labelClass}>{t('Description')}</label>
      <textarea
        id="edit-preset-description"
        bind:value={draft.description}
        rows="2"
        class="w-full resize-none border border-input bg-background px-2.5 py-1.5 text-xs text-foreground focus:border-ring focus:outline-none"
      ></textarea>
    </div>

    <section class="space-y-2">
      <h4 class="text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground">
        {t('Client')}
      </h4>
      <div class="grid grid-cols-2 gap-2">
        <div>
          <label for="edit-preset-client" class={labelClass}>{t('Client')}</label>
          <select
            id="edit-preset-client"
            bind:value={draft.settings.selectedClient}
            onchange={handleClientChange}
            class={inputClass}
          >
            <option value="">
              {defaultName
                ? t('Default client ({name})', { name: defaultName })
                : t('Default client')}
            </option>
            {#each clientOptions as definition (definition.id)}
              <option value={definition.id}>{definition.name || definition.id}</option>
            {/each}
          </select>
        </div>
        <div>
          <label for="edit-preset-version" class={labelClass}>{t('Version')}</label>
          <select
            id="edit-preset-version"
            bind:value={draft.settings.selectedClientVersion}
            disabled={usesDefaultClient || draft.settings.useLatestClientVersion}
            class={inputClass}
          >
            {#each versionOptions as version (version)}
              <option value={version}>{version}</option>
            {/each}
          </select>
        </div>
        <div>
          <label for="edit-preset-port" class={labelClass}>{PORT_FIELD.label}</label>
          <input
            id="edit-preset-port"
            type="number"
            step="1"
            min={PORT_FIELD.min}
            max={PORT_FIELD.max}
            bind:value={draft.settings.port}
            placeholder={portPlaceholder}
            class={inputClass}
          />
        </div>
        <label class="flex cursor-pointer items-center gap-2 self-end pb-2 text-xs text-foreground">
          <input
            type="checkbox"
            class="h-3.5 w-3.5 accent-foreground"
            bind:checked={draft.settings.vpnPortSync}
          />
          {t('Sync the port with the VPN')}
        </label>
      </div>
      {#if usesDefaultClient}
        <p class="text-[0.6875rem] text-muted-foreground">
          {t(
            'The default client decides the version: it follows the default client if it changes.'
          )}
        </p>
      {:else}
        <label class="flex cursor-pointer items-start gap-2 text-xs text-foreground">
          <input
            type="checkbox"
            class="mt-0.5 h-3.5 w-3.5 accent-foreground"
            bind:checked={draft.settings.useLatestClientVersion}
            onchange={handleLatestChange}
          />
          <span>
            {t('Always use the latest version of the client')}
            <span class="block text-[0.6875rem] text-muted-foreground">
              {t(
                'Newest saved version when applied, or the default client if this one was deleted.'
              )}
            </span>
          </span>
        </label>
      {/if}
    </section>

    {#each PRESET_FIELD_GROUPS as group (group.id)}
      <section class="space-y-2">
        <h4 class="text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground">
          {group.title}
        </h4>
        <div class="grid grid-cols-2 gap-x-3 gap-y-2">
          {#each group.fields as field (field.key)}
            {#if isFieldVisible(field, draft.settings)}
              {#if field.type === 'boolean'}
                <label
                  class="col-span-2 flex cursor-pointer items-center gap-2 text-xs text-foreground"
                >
                  <input
                    type="checkbox"
                    class="h-3.5 w-3.5 accent-foreground"
                    bind:checked={draft.settings[field.key]}
                  />
                  {field.label}
                </label>
              {:else if field.type === 'archive'}
                <ArchiveFields
                  idPrefix="edit-preset-archive"
                  class="col-span-2"
                  label={field.label}
                  bind:enabled={draft.settings[field.key]}
                  bind:dir={draft.settings[field.dirKey]}
                />
              {:else if field.type === 'select'}
                <div class="col-span-2">
                  <label for="edit-preset-{field.key}" class={labelClass}>{field.label}</label>
                  <select
                    id="edit-preset-{field.key}"
                    bind:value={draft.settings[field.key]}
                    class={inputClass}
                  >
                    {#each field.options as option (option.value)}
                      <option value={option.value}>{option.label}</option>
                    {/each}
                  </select>
                </div>
              {:else}
                <div>
                  <label for="edit-preset-{field.key}" class={labelClass}>
                    {field.label}{field.unit ? ` (${field.unit})` : ''}
                  </label>
                  <input
                    id="edit-preset-{field.key}"
                    type="number"
                    step="any"
                    min={field.min}
                    max={field.max}
                    bind:value={draft.settings[field.key]}
                    class={inputClass}
                  />
                </div>
              {/if}
            {/if}
          {/each}
        </div>
      </section>
    {/each}

    {#if error}
      <p class="text-sm text-stat-leecher" role="alert">{error}</p>
    {/if}
  </div>

  <div class="flex justify-end gap-3 border-t border-border p-4">
    <button
      type="button"
      onclick={close}
      disabled={saving}
      class="cursor-pointer border border-border px-2.5 py-1 text-[0.6875rem] font-medium transition-colors hover:bg-muted disabled:opacity-50"
    >
      {t('Cancel')}
    </button>
    <button
      type="button"
      onclick={save}
      disabled={saving}
      class="cursor-pointer bg-primary px-2.5 py-1 text-[0.6875rem] font-semibold text-primary-foreground transition-colors hover:bg-primary/90 disabled:opacity-50"
    >
      {saving ? t('Saving…') : t('Save changes')}
    </button>
  </div>
</BaseModal>
