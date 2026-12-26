<script>
  import { t, LANGUAGES, getLanguagePreference, setLanguage } from '$lib/i18n/index.js';
  import { instances, activeInstanceId, instanceActions } from '$lib/core/instanceStore.js';
  import { sameId } from '$lib/core/utils.js';
  import { get } from 'svelte/store';
  import { api, getRunMode } from '$lib/api.js';
  import {
    PROXY_TYPES,
    defaultPortFor,
    emptyProxyForm,
    errorText,
    formFromSettings,
    settingsFromForm,
    validateProxyForm,
  } from '$lib/proxy.js';
  import Button from '$lib/components/ui/button.svelte';
  import BaseModal from '../common/BaseModal.svelte';
  import { builtInPresets } from '$lib/presets/index.js';
  import {
    getDefaultPreset,
    getDefaultPresetId,
    setDefaultPreset,
    clearDefaultPreset,
    refreshDefaultPreset,
  } from '$lib/presets/defaultPreset.js';
  import {
    buildCustomPreset,
    buildPresetExportData,
    normalizePreset,
    normalizePresets,
    presetInstanceSettings,
    sanitizePresetSettings,
  } from '$lib/presets/customPreset.js';
  import {
    THEMES,
    getTheme,
    getLightTheme,
    getDarkTheme,
    selectTheme,
    selectLightTheme,
    selectDarkTheme,
  } from '$lib/themes/themeStore.svelte.js';
  import ThemeSelect from '../common/ThemeSelect.svelte';
  import { ZOOM_MAX, ZOOM_MIN, zoomPercent } from '$lib/core/zoom.js';
  import { getZoom, resetZoom, zoomIn, zoomOut } from '$lib/core/zoomStore.svelte.js';
  import {
    Settings,
    X,
    Check,
    Trash2,
    Pencil,
    Copy,
    Download,
    Upload,
    Save,
    Monitor,
    ZoomIn,
    ZoomOut,
  } from '@lucide/svelte';
  import PresetIcon from '../config/PresetIcon.svelte';
  import ClientsManager from '../config/ClientsManager.svelte';
  import PresetEditorDialog from '../config/PresetEditorDialog.svelte';
  import { buildDuplicatedPreset } from '$lib/presets/presetEditor.js';
  import {
    applyPresetClientFallback,
    describePresetClientProblem,
    inspectPresetClient,
  } from '$lib/presets/presetClientCheck.js';
  import ConfirmDialog from '../common/ConfirmDialog.svelte';
  import ImportanceBadge from '../common/ImportanceBadge.svelte';
  import { DETECTION_TIPS } from '$lib/stats/detectionTips.js';
  import { getClientCatalog, setClientCatalog } from '$lib/clients/clientCatalog.js';

  // Theme picker options, split by tone for the automatic light/dark pair
  const allThemeIds = Object.keys(THEMES);
  const lightThemeIds = Object.values(THEMES)
    .filter(info => info.isDark === false)
    .map(info => info.id);
  const darkThemeIds = Object.values(THEMES)
    .filter(info => info.isDark === true)
    .map(info => info.id);

  let { isOpen = $bindable(false) } = $props();

  // Check if running in Tauri
  const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

  // Interface zoom (global app preference)
  const isMac =
    typeof navigator !== 'undefined' && /mac/i.test(navigator.platform || navigator.userAgent);
  const modifierLabel = isMac ? '⌘' : 'Ctrl';
  let zoomValue = $derived(getZoom());
  let zoomPct = $derived(zoomPercent(zoomValue));

  // Subscribe to stores for reactivity
  let currentInstances = $state([]);
  let currentActiveId = $state(null);

  instances.subscribe(value => (currentInstances = value));
  activeInstanceId.subscribe(value => (currentActiveId = value));

  // Tab state
  let activeTab = $state('general');

  // Log level state (stored in localStorage)
  const LOG_LEVEL_KEY = 'rustatio-log-level';
  let logLevel = $state(localStorage.getItem(LOG_LEVEL_KEY) || 'info');

  function saveLogLevel(level) {
    logLevel = level;
    localStorage.setItem(LOG_LEVEL_KEY, level);
    api.setLogLevel(level);
  }

  // Window Close Behavior state
  const CLOSE_BEHAVIOR_KEY = 'rustatio-close-behavior';
  function getCloseBehavior() {
    return localStorage.getItem(CLOSE_BEHAVIOR_KEY) || 'prompt';
  }

  let closeBehavior = $state(getCloseBehavior());

  function saveCloseBehavior(behavior) {
    closeBehavior = behavior;
    localStorage.setItem(CLOSE_BEHAVIOR_KEY, behavior);
  }

  $effect(() => {
    if (isOpen) {
      closeBehavior = getCloseBehavior();
    }
  });

  // Client management: state file on server/desktop, localStorage in the browser build
  const clientsSupported = true;

  // Proxy settings (server and desktop only)
  const proxySupported = getRunMode() !== 'wasm';
  let proxyForm = $state(emptyProxyForm());
  let proxySaving = $state(false);
  let proxyTesting = $state(false);
  let proxyMessage = $state('');
  let proxyError = $state('');

  const socksLookupAvailable = $derived(proxyForm.type === 'socks4' || proxyForm.type === 'socks5');

  function handleProxyTypeChange(type) {
    proxyForm.type = type;
    if (!proxyForm.port) {
      proxyForm.port = String(defaultPortFor(type));
    }
  }

  async function loadProxySettings() {
    if (!proxySupported) return;
    try {
      proxyForm = formFromSettings(await api.getProxySettings());
      proxyError = '';
    } catch (e) {
      proxyError = t('Failed to load proxy settings: {errorText}', { errorText: errorText(e) });
    }
  }

  async function saveProxySettings() {
    proxyMessage = '';
    proxyError = validateProxyForm(proxyForm) || '';
    if (proxyError) return;

    proxySaving = true;
    try {
      const payload = settingsFromForm(proxyForm);
      await api.setProxySettings(payload);
      proxyForm = formFromSettings(payload);
      proxyMessage = t('Proxy settings saved and applied to instances');
      window.dispatchEvent(new Event('rustatio:refresh-network-status'));
    } catch (e) {
      proxyError = t('Failed to save proxy settings: {errorText}', { errorText: errorText(e) });
    } finally {
      proxySaving = false;
    }
  }

  async function testProxySettings() {
    proxyMessage = '';
    proxyError = validateProxyForm(proxyForm) || '';
    if (proxyError) return;

    proxyTesting = true;
    try {
      const result = await api.testProxy(settingsFromForm(proxyForm));
      proxyMessage = result?.ip
        ? t('Proxy connected - egress IP: {ip}', { ip: result.ip })
        : t('Proxy connection succeeded');
    } catch (e) {
      proxyError = t('Proxy test failed: {errorText}', { errorText: errorText(e) });
    } finally {
      proxyTesting = false;
    }
  }

  $effect(() => {
    if (isOpen) {
      loadProxySettings();
    }
  });

  let customPresets = $state([]);

  // Default preset state
  let defaultPresetId = $state(getDefaultPresetId());
  let defaultPresetName = $state(getDefaultPreset()?.name || t('Rustatio++ defaults'));

  async function loadPresetState() {
    try {
      customPresets = normalizePresets((await api.listCustomPresets()) || []);
      const preset = await refreshDefaultPreset();
      defaultPresetId = preset?.id || null;
      defaultPresetName = preset?.name || t('Rustatio++ defaults');
    } catch (e) {
      console.warn('Failed to load preset state:', e);
    }
  }

  async function setAsDefault(preset) {
    await setDefaultPreset(preset);
    defaultPresetId = preset.id;
    defaultPresetName = preset.name || t('Unnamed preset');
  }

  async function clearDefault() {
    await clearDefaultPreset();
    defaultPresetId = null;
    defaultPresetName = t('Rustatio++ defaults');
  }

  $effect(() => {
    if (isOpen) {
      loadPresetState();
    }
  });

  function close() {
    isOpen = false;
  }

  function applyPreset(preset) {
    const active = get(activeInstanceId);
    if (active !== null) {
      instanceActions.updateInstance(active, presetInstanceSettings(preset.settings));
    }
    close();
  }

  // Check if a preset matches the current instance settings
  function isPresetApplied(preset, instance) {
    if (!instance) return false;

    // Compare all settings in the preset with the instance
    for (const [key, value] of Object.entries(presetInstanceSettings(preset.settings))) {
      // Handle numeric comparisons with tolerance for floating point
      if (typeof value === 'number' && typeof instance[key] === 'number') {
        if (Math.abs(instance[key] - value) > 0.001) return false;
      } else if (instance[key] !== value) {
        return false;
      }
    }
    return true;
  }

  // Reactive check for applied presets - updates when instances or customPresets change
  let appliedPresetId = $derived.by(() => {
    // Access all reactive dependencies explicitly
    const instances = currentInstances;
    const activeId = currentActiveId;
    const custom = customPresets; // Must access to make reactive

    if (!instances || activeId === null) return null;

    const instance = instances.find(i => sameId(i.id, activeId));
    if (!instance) return null;

    // Check built-in presets
    for (const preset of builtInPresets) {
      if (isPresetApplied(preset, instance)) return preset.id;
    }
    // Check custom presets
    for (const preset of custom) {
      if (isPresetApplied(preset, instance)) return preset.id;
    }
    return null;
  });

  // Export current config as a custom preset
  let exportError = $state('');
  let exportSuccess = $state('');
  let showExportDialog = $state(false);
  let showSaveDialog = $state(false);
  let exportPresetName = $state('');
  let exportPresetDescription = $state('');
  // Custom presets follow the client updates by default (like the built-in presets)
  let exportUseLatestVersion = $state(true);

  function getActiveInstanceOrThrow() {
    const active = get(activeInstanceId);
    if (active === null) {
      throw new Error(t('No active instance. Select an instance first.'));
    }

    const currentItems = get(instances);
    const instance = currentItems.find(i => sameId(i.id, active));
    if (!instance) {
      throw new Error(t('Instance not found.'));
    }

    return instance;
  }

  function resetPresetDialog() {
    exportError = '';
    exportSuccess = '';
    exportPresetName = '';
    exportPresetDescription = '';
    exportUseLatestVersion = true;
  }

  function openSaveDialog() {
    resetPresetDialog();

    try {
      getActiveInstanceOrThrow();
      showSaveDialog = true;
    } catch (err) {
      exportError = err.message;
    }
  }

  function openExportDialog() {
    resetPresetDialog();

    try {
      getActiveInstanceOrThrow();
      showExportDialog = true;
    } catch (err) {
      exportError = err.message;
    }
  }

  async function savePreset(setDefault = false) {
    exportError = '';
    exportSuccess = '';

    try {
      const instance = getActiveInstanceOrThrow();
      const preset = buildCustomPreset(instance, {
        name: exportPresetName,
        description: exportPresetDescription,
        useLatestClientVersion: exportUseLatestVersion,
      });

      await api.upsertCustomPreset(preset);
      customPresets = [...customPresets.filter(p => p.id !== preset.id), preset];

      if (setDefault) {
        await setAsDefault(preset);
      }

      exportSuccess = setDefault
        ? t('Preset "{name}" saved and set as default', { name: preset.name })
        : t('Preset "{name}" saved successfully', { name: preset.name });
      showSaveDialog = false;
    } catch (err) {
      exportError = err.message;
    }
  }

  async function exportPreset() {
    exportError = '';
    exportSuccess = '';
    let presetData;

    try {
      const instance = getActiveInstanceOrThrow();
      presetData = buildPresetExportData(instance, {
        name: exportPresetName,
        description: exportPresetDescription,
        useLatestClientVersion: exportUseLatestVersion,
      });
    } catch (err) {
      exportError = err.message;
      return;
    }

    // Create a safe filename from the preset name
    const safeFilename = presetData.name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-|-$/g, '');
    const defaultFilename = `rustatio-preset-${safeFilename || 'custom'}.json`;
    const jsonString = JSON.stringify(presetData, null, 2);

    if (isTauri) {
      // Use Tauri save dialog + write_file command
      try {
        const { save } = await import('@tauri-apps/plugin-dialog');
        const filePath = await save({
          defaultPath: defaultFilename,
          filters: [{ name: 'JSON', extensions: ['json'] }],
        });

        if (filePath) {
          const { invoke } = await import('@tauri-apps/api/core');
          await invoke('write_file', { path: filePath, contents: jsonString });
          exportSuccess = t('Config exported successfully');
          showExportDialog = false;
        }
      } catch (err) {
        console.error('Export failed:', err);
        // Tauri commands reject with a plain string, not an Error
        exportError = t('Export failed: {value}', { value: err?.message ?? err });
      }
    } else {
      // Browser: use download with suggested filename
      try {
        const blob = new Blob([jsonString], { type: 'application/json' });
        const url = URL.createObjectURL(blob);

        const a = document.createElement('a');
        a.href = url;
        a.download = defaultFilename;
        document.body.appendChild(a);
        a.click();
        document.body.removeChild(a);
        URL.revokeObjectURL(url);

        exportSuccess = t('Config exported successfully');
        showExportDialog = false;
      } catch (err) {
        console.error('Export failed:', err);
        exportError = t('Export failed: {value}', { value: err?.message ?? err });
      }
    }
  }

  // Import preset from file
  let fileInput = $state(null);
  let importError = $state('');
  let importSuccess = $state('');

  function triggerImport() {
    fileInput?.click();
  }

  // The client of an imported preset must be installed: otherwise the user is warned and the
  // preset can be imported with the default client instead
  let clientFallbackOpen = $state(false);
  let clientFallbackProblem = $state(null);
  let clientFallbackResolve = null;

  function askClientFallback(problem) {
    clientFallbackProblem = problem;
    clientFallbackOpen = true;
    return new Promise(resolve => {
      clientFallbackResolve = resolve;
    });
  }

  function answerClientFallback(accepted) {
    clientFallbackResolve?.(accepted);
    clientFallbackResolve = null;
  }

  async function installedClients() {
    try {
      const definitions = (await api.listClientDefinitions()) || [];
      setClientCatalog(definitions);
      return definitions;
    } catch (err) {
      console.warn('Failed to load the clients to check the preset:', err);
      return getClientCatalog();
    }
  }

  async function handleFileImport(event) {
    const file = event.target.files?.[0];
    if (!file) return;

    importError = '';
    importSuccess = '';

    try {
      const text = await file.text();
      const data = JSON.parse(text);

      // Validate preset structure
      if (
        data?.type !== 'rustatio-preset' ||
        !data.settings ||
        typeof data.settings !== 'object' ||
        Array.isArray(data.settings)
      ) {
        throw new Error(t('Invalid preset file format'));
      }

      // Only the known settings: the file may come from anyone
      let presetSettings = sanitizePresetSettings(data.settings);

      const problem = inspectPresetClient(presetSettings, await installedClients());
      if (problem) {
        const accepted = await askClientFallback(problem);
        if (!accepted) {
          importError = t('Import cancelled: the client of the preset is not available.');
          return;
        }
        presetSettings = applyPresetClientFallback(presetSettings, problem);
      }

      // Create custom preset object
      const newPreset = normalizePreset({
        id: `custom-${Date.now()}`,
        name: (typeof data.name === 'string' && data.name.trim()) || t('Imported Preset'),
        description:
          (typeof data.description === 'string' && data.description) || t('Imported custom preset'),
        icon: (typeof data.icon === 'string' && data.icon) || 'folder',
        custom: true,
        created_at: data.created_at || data.createdAt || new Date().toISOString(),
        settings: presetSettings,
      });

      // Add to custom presets
      await api.upsertCustomPreset(newPreset);
      customPresets = [...customPresets.filter(p => p.id !== newPreset.id), newPreset];

      const usedClient =
        `${newPreset.settings.selectedClient} ${newPreset.settings.selectedClientVersion ?? ''}`.trim();
      importSuccess = problem
        ? t('Preset "{name}" imported with {usedClient}', { name: newPreset.name, usedClient })
        : t('Preset "{name}" imported successfully', { name: newPreset.name });
    } catch (err) {
      importError = t('Failed to import: {message}', { message: err.message });
    } finally {
      // Reset file input
      if (fileInput) fileInput.value = '';
    }
  }

  // Edit a custom preset
  let showEditDialog = $state(false);
  let editingPreset = $state(null);

  // Client definitions given to the editor (versions of each client). Loaded when it opens: the
  // catalog may still be empty if no preset was applied or imported before.
  let editorDefinitions = $state([]);

  async function openEditPreset(preset) {
    editorDefinitions = await installedClients();
    editingPreset = preset;
    showEditDialog = true;
  }

  // Copy of a preset (custom or built-in) saved as a custom preset, opened right away in the
  // editor to give it its own settings. The copy is not made the default preset.
  async function duplicatePreset(preset) {
    try {
      const copy = buildDuplicatedPreset(preset, {
        existingNames: customPresets.map(item => item.name),
      });
      await api.upsertCustomPreset(copy);
      customPresets = [...customPresets, copy];
      openEditPreset(copy);
    } catch (err) {
      console.error('Failed to duplicate preset:', err);
      alert(err?.message || t('Failed to duplicate preset'));
    }
  }

  async function saveEditedPreset(edited) {
    await api.upsertCustomPreset(edited);
    customPresets = customPresets.map(item => (item.id === edited.id ? edited : item));

    // The default preset is a copy of the preset it was made from: refresh it so that the
    // torrents added from now on (manually or by the watch folder) use the edited settings
    if (defaultPresetId === edited.id) {
      await setAsDefault(edited);
    }
  }

  async function deleteCustomPreset(presetId) {
    await api.deleteCustomPreset(presetId);
    customPresets = customPresets.filter(p => p.id !== presetId);
    if (defaultPresetId === presetId) {
      await clearDefault();
    }
  }
</script>

{#if isOpen}
  <BaseModal
    bind:open={isOpen}
    onClose={close}
    titleId="settings-title"
    maxWidthClass="max-w-2xl"
    panelClass="max-h-[85vh] flex flex-col"
  >
    <!-- Header -->
    <div class="flex flex-shrink-0 items-center justify-between border-b border-border px-3 py-2">
      <div class="flex items-center gap-2">
        <span class="flex h-6 w-6 items-center justify-center border border-border bg-muted">
          <Settings size={12} class="text-muted-foreground" />
        </span>
        <div>
          <h2
            id="settings-title"
            class="text-xs font-semibold uppercase tracking-wider text-foreground"
          >
            {t('Settings')}
          </h2>
          <p class="text-[0.625rem] text-muted-foreground">{t('Presets and configuration')}</p>
        </div>
      </div>
      <button
        onclick={close}
        class="flex h-6 w-6 cursor-pointer items-center justify-center text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
        aria-label={t('Close dialog')}
      >
        <X size={14} />
      </button>
    </div>

    <!-- Tabs -->
    <div class="flex flex-shrink-0 border-b border-border">
      <button
        class="flex-1 cursor-pointer px-3 py-1.5 text-[0.6875rem] font-medium transition-colors {activeTab ===
        'general'
          ? 'border-b-2 border-primary bg-primary/5 text-primary'
          : 'text-muted-foreground hover:text-foreground'}"
        onclick={() => (activeTab = 'general')}
      >
        {t('General')}
      </button>
      {#if proxySupported}
        <button
          class="flex-1 cursor-pointer px-3 py-1.5 text-[0.6875rem] font-medium transition-colors {activeTab ===
          'connection'
            ? 'border-b-2 border-primary bg-primary/5 text-primary'
            : 'text-muted-foreground hover:text-foreground'}"
          onclick={() => (activeTab = 'connection')}
        >
          {t('Connection')}
        </button>
      {/if}
      {#if clientsSupported}
        <button
          class="flex-1 cursor-pointer px-3 py-1.5 text-[0.6875rem] font-medium transition-colors {activeTab ===
          'clients'
            ? 'border-b-2 border-primary bg-primary/5 text-primary'
            : 'text-muted-foreground hover:text-foreground'}"
          onclick={() => (activeTab = 'clients')}
        >
          {t('Clients')}
        </button>
      {/if}
      <button
        class="flex-1 cursor-pointer px-3 py-1.5 text-[0.6875rem] font-medium transition-colors {activeTab ===
        'presets'
          ? 'border-b-2 border-primary bg-primary/5 text-primary'
          : 'text-muted-foreground hover:text-foreground'}"
        onclick={() => (activeTab = 'presets')}
      >
        {t('Presets')}
      </button>
      <button
        class="flex-1 cursor-pointer px-3 py-1.5 text-[0.6875rem] font-medium transition-colors {activeTab ===
        'tips'
          ? 'border-b-2 border-primary bg-primary/5 text-primary'
          : 'text-muted-foreground hover:text-foreground'}"
        onclick={() => (activeTab = 'tips')}
      >
        {t('Detection tips')}
      </button>
    </div>

    <!-- Content -->
    <div class="flex-1 overflow-y-auto p-3">
      {#if activeTab === 'general'}
        <!-- General Settings Tab -->
        <div class="space-y-3">
          <p class="text-[0.6875rem] text-muted-foreground">
            {t('Configure general application settings.')}
          </p>

          <!-- Log Level Section -->
          <div class="border border-border p-3">
            <h3
              class="mb-1.5 text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground"
            >
              {t('Log level')}
            </h3>
            <p class="mb-2.5 text-[0.6875rem] text-muted-foreground">
              {t(
                'Set the verbosity of logs displayed in the console. Higher levels show more detailed information for debugging.'
              )}
            </p>
            <div class="flex items-center gap-4">
              <label for="logLevel" class="min-w-[3.75rem] text-[0.6875rem] text-muted-foreground">
                {t('Level')}
              </label>
              <select
                id="logLevel"
                value={logLevel}
                onchange={e => saveLogLevel(e.target.value)}
                class="h-8 w-40 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none"
              >
                <option value="error">{t('Error')}</option>
                <option value="warn">{t('Warning')}</option>
                <option value="info">{t('Info')}</option>
                <option value="debug">{t('Debug')}</option>
                <option value="trace">{t('Trace')}</option>
              </select>
            </div>
            <div class="mt-3 text-xs text-muted-foreground space-y-1">
              <p><strong>{t('Error:')}</strong> {t('Only critical errors')}</p>
              <p><strong>{t('Warning:')}</strong> {t('Errors and warnings')}</p>
              <p><strong>{t('Info:')}</strong> {t('General information (default)')}</p>
              <p><strong>{t('Debug:')}</strong> {t('Detailed debugging information')}</p>
              <p>
                <strong>{t('Trace:')}</strong>
                {t('Very verbose, includes all internal operations')}
              </p>
            </div>
            <p class="mt-3 text-xs text-muted-foreground italic">
              {t('Note: Log level changes apply to the backend.')}
            </p>
          </div>

          <!-- Window Behavior Section (Tauri only) -->
          {#if isTauri}
            <div class="border border-border p-3">
              <h3
                class="mb-1.5 text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground"
              >
                {t('Window Behavior')}
              </h3>
              <p class="mb-2.5 text-[0.6875rem] text-muted-foreground">
                {t('Choose the action that occurs when you click the window close button.')}
              </p>
              <div class="flex items-center gap-4">
                <label
                  for="closeBehavior"
                  class="min-w-[3.75rem] text-[0.6875rem] text-muted-foreground"
                >
                  {t('On Close')}
                </label>
                <select
                  id="closeBehavior"
                  value={closeBehavior}
                  onchange={e => saveCloseBehavior(e.target.value)}
                  class="h-8 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none w-56"
                >
                  <option value="prompt">{t('Ask every time')}</option>
                  <option value="tray">{t('Minimize to tray')}</option>
                  <option value="quit">{t('Quit application')}</option>
                </select>
              </div>
              <div class="mt-3 text-xs text-muted-foreground space-y-1">
                <p><strong>{t('Ask every time:')}</strong> {t('Show a prompt to choose action')}</p>
                <p>
                  <strong>{t('Minimize to tray:')}</strong>
                  {t('Keep app running in background')}
                </p>
                <p>
                  <strong>{t('Quit application:')}</strong>
                  {t('Completely close the application')}
                </p>
              </div>
            </div>
          {/if}

          <!-- Language Section -->
          <div class="border border-border p-3">
            <h3
              class="mb-1.5 text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground"
            >
              {t('Language')}
            </h3>
            <p class="mb-2.5 text-[0.6875rem] text-muted-foreground">
              {t('Interface language. The page reloads when you change it.')}
            </p>
            <div class="flex items-center gap-4">
              <label
                for="languageSelect"
                class="min-w-[3.75rem] text-[0.6875rem] text-muted-foreground"
              >
                {t('Language')}
              </label>
              <select
                id="languageSelect"
                value={getLanguagePreference()}
                onchange={e => setLanguage(e.target.value)}
                class="h-8 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none w-56"
              >
                <option value="auto">{t('Automatic (browser language)')}</option>
                {#each LANGUAGES as language (language.code)}
                  <option value={language.code}>{language.name}</option>
                {/each}
              </select>
            </div>
          </div>

          <!-- Theme Section -->
          <div class="border border-border p-3">
            <h3
              class="mb-1.5 text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground"
            >
              {t('Theme')}
            </h3>
            <p class="mb-2.5 text-[0.6875rem] text-muted-foreground">
              {t('Choose your preferred color theme.')}
            </p>
            <div class="flex items-center gap-4">
              <label
                for="themeSelect"
                class="min-w-[3.75rem] text-[0.6875rem] text-muted-foreground"
              >
                {t('Theme')}
              </label>
              <ThemeSelect
                id="themeSelect"
                class="w-56"
                value={getTheme()}
                themes={allThemeIds}
                onchange={selectTheme}
              />
            </div>
            <p class="mt-3 text-xs text-muted-foreground">
              {THEMES[getTheme()]?.description || ''}
            </p>
            <p class="mt-3 mb-2 text-[0.6875rem] text-muted-foreground">
              {t(
                'Automatic light and dark pair, applied when Theme is Automatic (follows your OS preference). Changing either one switches Theme to Automatic; picking a theme above updates both to its family counterparts.'
              )}
            </p>
            <div class="flex items-center gap-4">
              <label
                for="lightThemeSelect"
                class="min-w-[3.75rem] text-[0.6875rem] text-muted-foreground"
              >
                {t('Light')}
              </label>
              <ThemeSelect
                id="lightThemeSelect"
                class="w-56"
                label={t('Light theme')}
                value={getLightTheme()}
                themes={lightThemeIds}
                onchange={selectLightTheme}
              />
            </div>
            <div class="mt-2 flex items-center gap-4">
              <label
                for="darkThemeSelect"
                class="min-w-[3.75rem] text-[0.6875rem] text-muted-foreground"
              >
                {t('Dark')}
              </label>
              <ThemeSelect
                id="darkThemeSelect"
                class="w-56"
                label={t('Dark theme')}
                value={getDarkTheme()}
                themes={darkThemeIds}
                onchange={selectDarkTheme}
              />
            </div>
          </div>

          <!-- Interface Section -->
          <div class="border border-border p-3">
            <h3
              class="mb-1.5 text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground"
            >
              {t('Interface')}
            </h3>
            <p class="mb-2.5 text-[0.6875rem] text-muted-foreground">
              {t('Scale the whole interface up or down.')}
            </p>
            <div class="flex items-center gap-4">
              <span
                class="flex min-w-[3.75rem] items-center gap-1.5 text-[0.6875rem] text-muted-foreground"
              >
                <Monitor size={12} />
                {t('Zoom')}
              </span>
              <div class="flex items-center gap-1">
                <button
                  type="button"
                  class="flex h-6 w-6 cursor-pointer items-center justify-center border border-border text-muted-foreground transition-colors hover:bg-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-40"
                  onclick={zoomOut}
                  disabled={zoomValue <= ZOOM_MIN}
                  title={t('Zoom out')}
                  aria-label={t('Zoom out')}
                >
                  <ZoomOut size={12} />
                </button>
                <span
                  class="w-10 text-center text-xs font-semibold tabular-nums text-foreground"
                  title={t('Interface zoom')}
                >
                  {zoomPct}%
                </span>
                <button
                  type="button"
                  class="flex h-6 w-6 cursor-pointer items-center justify-center border border-border text-muted-foreground transition-colors hover:bg-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-40"
                  onclick={zoomIn}
                  disabled={zoomValue >= ZOOM_MAX}
                  title={t('Zoom in')}
                  aria-label={t('Zoom in')}
                >
                  <ZoomIn size={12} />
                </button>
                <button
                  type="button"
                  class="ml-1 h-6 cursor-pointer border border-border px-2 text-[0.625rem] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-40"
                  onclick={resetZoom}
                  disabled={zoomPct === 100}
                  title={t('Reset zoom to 100%')}
                >
                  {t('Reset')}
                </button>
              </div>
            </div>
            <p class="mt-2 text-[0.625rem] leading-4 text-muted-foreground">
              {t(
                'Shortcuts: {modifierLabel} + / {modifierLabel2} − · {modifierLabel3} + wheel · {modifierLabel4} 0 resets.',
                {
                  modifierLabel,
                  modifierLabel2: modifierLabel,
                  modifierLabel3: modifierLabel,
                  modifierLabel4: modifierLabel,
                }
              )}
            </p>
          </div>
        </div>
      {:else if activeTab === 'connection'}
        <!-- Connection Settings Tab -->
        <div class="space-y-3">
          <p class="text-[0.6875rem] text-muted-foreground">
            {t(
              'Route tracker traffic through a proxy instead of a full VPN. Changes apply to new and running instances.'
            )}
          </p>

          <label class="flex cursor-pointer items-center gap-2 text-xs text-foreground">
            <input
              type="checkbox"
              bind:checked={proxyForm.enabled}
              class="h-3.5 w-3.5 cursor-pointer accent-foreground"
            />
            {t('Use a proxy for tracker traffic')}
          </label>

          <fieldset class="border border-border p-3" disabled={!proxyForm.enabled}>
            <legend
              class="px-1 text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground"
            >
              {t('Proxy Server')}
            </legend>

            <div class="flex flex-wrap items-center gap-2">
              <label for="proxyType" class="text-[0.6875rem] text-muted-foreground">
                {t('Type')}
              </label>
              <select
                id="proxyType"
                value={proxyForm.type}
                onchange={e => handleProxyTypeChange(e.target.value)}
                class="h-8 w-28 border border-input bg-background px-2 text-xs text-foreground focus:border-ring focus:outline-none"
              >
                {#each PROXY_TYPES as type (type.id)}
                  <option value={type.id}>{type.label}</option>
                {/each}
              </select>

              <label for="proxyHost" class="ml-1 text-[0.6875rem] text-muted-foreground">
                {t('Host')}
              </label>
              <input
                id="proxyHost"
                type="text"
                bind:value={proxyForm.host}
                placeholder="127.0.0.1"
                class="h-8 min-w-[8rem] flex-1 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none"
              />

              <label for="proxyPort" class="text-[0.6875rem] text-muted-foreground">
                {t('Port')}
              </label>
              <input
                id="proxyPort"
                type="text"
                inputmode="numeric"
                bind:value={proxyForm.port}
                class="h-8 w-20 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none"
              />
            </div>

            <label
              class="mt-3 flex items-center gap-2 text-xs {socksLookupAvailable
                ? 'cursor-pointer text-foreground'
                : 'text-muted-foreground'}"
            >
              <input
                type="checkbox"
                bind:checked={proxyForm.resolveHostnameViaProxy}
                disabled={!socksLookupAvailable}
                class="h-3.5 w-3.5 accent-foreground"
              />
              {t('Perform hostname lookup via proxy')}
            </label>

            <fieldset class="mt-3 border border-border p-3">
              <legend class="px-1">
                <label
                  class="flex cursor-pointer items-center gap-2 text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground"
                >
                  <input
                    type="checkbox"
                    bind:checked={proxyForm.authentication}
                    class="h-3.5 w-3.5 cursor-pointer accent-foreground"
                  />
                  {t('Authentication')}
                </label>
              </legend>

              <div class="space-y-1.5">
                <div class="flex items-center gap-2">
                  <label for="proxyUsername" class="w-20 text-[0.6875rem] text-muted-foreground">
                    {t('Username')}
                  </label>
                  <input
                    id="proxyUsername"
                    type="text"
                    bind:value={proxyForm.username}
                    disabled={!proxyForm.authentication}
                    class="h-8 flex-1 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none disabled:opacity-50"
                  />
                </div>
                <div class="flex items-center gap-2">
                  <label for="proxyPassword" class="w-20 text-[0.6875rem] text-muted-foreground">
                    {t('Password')}
                  </label>
                  <input
                    id="proxyPassword"
                    type="password"
                    bind:value={proxyForm.password}
                    disabled={!proxyForm.authentication}
                    class="h-8 flex-1 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none disabled:opacity-50"
                  />
                </div>
              </div>

              <p class="mt-2 text-[0.625rem] text-muted-foreground">
                {t('Note: the password is saved unencrypted.')}
              </p>
            </fieldset>
          </fieldset>

          <div class="flex items-center gap-2">
            <Button size="sm" onclick={saveProxySettings} disabled={proxySaving}>
              <Save size={12} />
              {proxySaving ? 'Saving...' : t('Save')}
            </Button>
            <Button
              size="sm"
              variant="outline"
              onclick={testProxySettings}
              disabled={proxyTesting || !proxyForm.enabled || !proxyForm.host}
            >
              {proxyTesting ? 'Testing...' : t('Test connection')}
            </Button>
          </div>

          {#if proxyError}
            <p class="text-xs text-stat-leecher">{proxyError}</p>
          {:else if proxyMessage}
            <p class="text-xs text-stat-upload">{proxyMessage}</p>
          {/if}

          <p class="text-xs text-muted-foreground">
            {t(
              'SOCKS5/SOCKS4 with hostname lookup resolve DNS through the proxy (recommended). In Docker, use the host address (e.g. host.docker.internal) instead of localhost.'
            )}
          </p>
        </div>
      {:else if activeTab === 'clients'}
        <!-- Clients Tab -->
        <ClientsManager />
      {:else if activeTab === 'presets'}
        <!-- Presets Tab -->
        <div class="space-y-6">
          <!-- Info box about Apply vs Default -->
          <div class="border border-border bg-background p-3">
            <p class="text-[0.6875rem] text-muted-foreground">
              <span class="font-semibold text-foreground">{t('Apply')}</span>
              {t('applies a preset to the current instance only.')}
              <span class="font-semibold text-foreground">{t('Set Default')}</span>
              {t("makes new instances/torrents use this preset's settings automatically.")}
            </p>
            <p class="text-xs text-muted-foreground mt-2">
              {t('Default used for watch-folder imports:')}
              <span class="text-foreground font-medium">{defaultPresetName}</span>
            </p>
          </div>

          <!-- Built-in Presets -->
          <div>
            <h3
              class="mb-2 text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground"
            >
              {t('Built-in Presets')}
            </h3>
            <div class="space-y-3">
              {#each builtInPresets as preset (preset.id)}
                <div
                  class="border border-border p-3 transition-colors hover:border-primary/40 {preset.recommended
                    ? 'ring-1 ring-primary/30'
                    : ''}"
                >
                  <!-- Header row with title and action button -->
                  <div class="flex items-start justify-between gap-3 mb-2">
                    <div class="flex items-center gap-2 flex-wrap flex-1 min-w-0">
                      <PresetIcon icon={preset.icon} size={20} class="flex-shrink-0 text-primary" />
                      <h3 class="font-semibold text-foreground">{preset.name}</h3>
                      {#if preset.recommended}
                        <span
                          class="border border-primary/40 bg-primary/10 px-1.5 py-px text-[0.5625rem] font-semibold uppercase tracking-wider text-primary"
                        >
                          {t('Recommended')}
                        </span>
                      {/if}
                    </div>
                    <!-- Action buttons in header -->
                    <div class="flex items-center gap-1 flex-shrink-0">
                      {#if appliedPresetId === preset.id}
                        <span
                          class="inline-flex items-center gap-1 border border-stat-upload/40 bg-stat-upload/10 px-1.5 py-0.5 text-[0.625rem] font-semibold text-stat-upload"
                        >
                          <Check size={14} strokeWidth={2.5} />
                          {t('Applied')}
                        </span>
                      {:else}
                        <Button size="sm" onclick={() => applyPreset(preset)}>{t('Apply')}</Button>
                      {/if}
                      {#if defaultPresetId === preset.id}
                        <button
                          onclick={() => clearDefault()}
                          class="ml-1 cursor-pointer border border-primary/40 bg-primary/10 px-1.5 py-0.5 text-[0.625rem] font-medium text-primary transition-colors hover:bg-primary/20"
                          title={t('Click to clear default')}
                        >
                          {t('★ Default')}
                        </button>
                      {:else}
                        <button
                          onclick={() => setAsDefault(preset)}
                          class="ml-1 cursor-pointer border border-border px-1.5 py-0.5 text-[0.625rem] font-medium transition-colors hover:bg-muted"
                          title={t('Set as default for new instances')}
                        >
                          {t('Set Default')}
                        </button>
                      {/if}
                      <button
                        onclick={() => duplicatePreset(preset)}
                        class="p-2 rounded text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                        aria-label={t('Duplicate preset')}
                        title={t('Duplicate as a custom preset')}
                      >
                        <Copy size={16} />
                      </button>
                    </div>
                  </div>

                  <p class="mb-2 text-[0.6875rem] text-muted-foreground">{preset.description}</p>

                  <!-- Settings preview -->
                  <div class="flex flex-wrap gap-2 text-xs mb-2">
                    <span class="px-2 py-1 bg-muted rounded">
                      {t('↑ {uploadRate} KB/s', { uploadRate: preset.settings.uploadRate })}
                    </span>
                    <span class="px-2 py-1 bg-muted rounded">
                      {t('↓ {downloadRate} KB/s', {
                        downloadRate: preset.settings.downloadRate,
                      })}
                    </span>
                    {#if preset.settings.randomizeRates}
                      <span class="px-2 py-1 bg-muted rounded">
                        ±{preset.settings.randomRangePercent}%
                      </span>
                    {/if}
                    {#if preset.settings.progressiveRatesEnabled}
                      <span class="px-2 py-1 bg-stat-upload/20 text-stat-upload rounded">
                        {t('Progressive')}
                      </span>
                    {/if}
                    {#if preset.settings.selectedClient}
                      <span class="px-2 py-1 bg-purple-500/20 text-purple-500 rounded capitalize">
                        {preset.settings.selectedClient}
                      </span>
                    {/if}
                    <!-- Stop conditions -->
                    {#if preset.settings.stopAtRatioEnabled}
                      <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                        {t('Stop @ {stopAtRatio}x', {
                          stopAtRatio: preset.settings.stopAtRatio,
                        })}
                      </span>
                    {/if}
                    {#if preset.settings.stopAtUploadedEnabled}
                      <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                        {t('Stop @ {stopAtUploadedGB} GB ↑', {
                          stopAtUploadedGB: preset.settings.stopAtUploadedGB,
                        })}
                      </span>
                    {/if}
                    {#if preset.settings.stopAtDownloadedEnabled}
                      <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                        {t('Stop @ {stopAtDownloadedGB} GB ↓', {
                          stopAtDownloadedGB: preset.settings.stopAtDownloadedGB,
                        })}
                      </span>
                    {/if}
                    {#if preset.settings.stopAtSeedTimeEnabled}
                      <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                        {t('Stop @ {stopAtSeedTimeHours}h', {
                          stopAtSeedTimeHours: preset.settings.stopAtSeedTimeHours,
                        })}
                      </span>
                    {/if}
                    {#if preset.settings.idleWhenNoLeechers}
                      <span class="px-2 py-1 bg-purple-500/20 text-purple-500 rounded">
                        {t('Idle: No Leechers')}
                      </span>
                    {/if}
                    {#if preset.settings.idleWhenNoSeeders}
                      <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                        {t('Idle: No Seeders')}
                      </span>
                    {/if}
                  </div>

                  <!-- Tips -->
                  <details class="text-xs">
                    <summary
                      class="cursor-pointer text-muted-foreground hover:text-foreground transition-colors"
                    >
                      {t('Why these settings?')}
                    </summary>
                    <ul class="mt-2 space-y-1 text-muted-foreground pl-4">
                      {#each preset.tips as tip, tipIndex (tipIndex)}
                        <li class="list-disc">{tip}</li>
                      {/each}
                    </ul>
                  </details>
                </div>
              {/each}
            </div>
          </div>

          <!-- Custom Presets -->
          <div>
            <h3
              class="mb-2 text-[0.625rem] font-semibold uppercase tracking-[0.14em] text-muted-foreground"
            >
              {t('Custom Presets')}
            </h3>

            {#if customPresets.length > 0}
              <div class="space-y-3 mb-4">
                {#each customPresets as preset (preset.id)}
                  <div class="border border-border p-3 transition-colors hover:border-primary/40">
                    <!-- Header row with title and action buttons -->
                    <div class="flex items-start justify-between gap-3 mb-2">
                      <div class="flex items-center gap-2 flex-wrap flex-1 min-w-0">
                        <PresetIcon
                          icon={preset.icon}
                          size={20}
                          class="flex-shrink-0 text-primary"
                        />
                        <h3 class="font-semibold text-foreground">{preset.name}</h3>
                        <span
                          class="border border-border bg-muted px-1.5 py-px text-[0.5625rem] uppercase tracking-wider text-muted-foreground"
                        >
                          {t('Custom')}
                        </span>
                      </div>
                      <!-- Action buttons in header -->
                      <div class="flex items-center gap-1 flex-shrink-0">
                        {#if appliedPresetId === preset.id}
                          <span
                            class="inline-flex items-center gap-1 border border-stat-upload/40 bg-stat-upload/10 px-1.5 py-0.5 text-[0.625rem] font-semibold text-stat-upload"
                          >
                            <Check size={14} strokeWidth={2.5} />
                            {t('Applied')}
                          </span>
                        {:else}
                          <Button size="sm" onclick={() => applyPreset(preset)}>
                            {t('Apply')}
                          </Button>
                        {/if}
                        {#if defaultPresetId === preset.id}
                          <button
                            onclick={() => clearDefault()}
                            class="cursor-pointer border border-primary/40 bg-primary/10 px-1.5 py-0.5 text-[0.625rem] font-medium text-primary transition-colors hover:bg-primary/20"
                            title={t('Click to clear default')}
                          >
                            {t('★ Default')}
                          </button>
                        {:else}
                          <button
                            onclick={() => setAsDefault(preset)}
                            class="cursor-pointer border border-border px-1.5 py-0.5 text-[0.625rem] font-medium transition-colors hover:bg-muted"
                            title={t('Set as default for new instances')}
                          >
                            {t('Set Default')}
                          </button>
                        {/if}
                        <button
                          onclick={() => duplicatePreset(preset)}
                          class="p-2 rounded text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                          aria-label={t('Duplicate preset')}
                          title={t('Duplicate preset')}
                        >
                          <Copy size={16} />
                        </button>
                        <button
                          onclick={() => openEditPreset(preset)}
                          class="p-2 rounded text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                          aria-label={t('Edit preset')}
                          title={t('Edit preset')}
                        >
                          <Pencil size={16} />
                        </button>
                        <button
                          onclick={() => deleteCustomPreset(preset.id)}
                          class="p-2 rounded hover:bg-stat-leecher/10 text-muted-foreground hover:text-stat-leecher transition-colors"
                          aria-label={t('Delete preset')}
                        >
                          <Trash2 size={16} />
                        </button>
                      </div>
                    </div>

                    <p class="mb-2 text-[0.6875rem] text-muted-foreground">{preset.description}</p>

                    <!-- Settings preview -->
                    <div class="flex flex-wrap gap-2 text-xs">
                      <span class="px-2 py-1 bg-muted rounded">
                        {t('↑ {uploadRate} KB/s', {
                          uploadRate: preset.settings.uploadRate,
                        })}
                      </span>
                      <span class="px-2 py-1 bg-muted rounded">
                        {t('↓ {downloadRate} KB/s', {
                          downloadRate: preset.settings.downloadRate,
                        })}
                      </span>
                      {#if preset.settings.randomizeRates}
                        <span class="px-2 py-1 bg-muted rounded">
                          ±{preset.settings.randomRangePercent}%
                        </span>
                      {/if}
                      {#if preset.settings.progressiveRatesEnabled}
                        <span class="px-2 py-1 bg-stat-upload/20 text-stat-upload rounded">
                          {t('Progressive')}
                        </span>
                      {/if}
                      {#if preset.settings.selectedClient}
                        <span class="px-2 py-1 bg-purple-500/20 text-purple-500 rounded capitalize">
                          {preset.settings.selectedClient}
                        </span>
                      {/if}
                      <!-- Stop conditions -->
                      {#if preset.settings.stopAtRatioEnabled}
                        <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                          {t('Stop @ {stopAtRatio}x', {
                            stopAtRatio: preset.settings.stopAtRatio,
                          })}
                        </span>
                      {/if}
                      {#if preset.settings.stopAtUploadedEnabled}
                        <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                          {t('Stop @ {stopAtUploadedGB} GB ↑', {
                            stopAtUploadedGB: preset.settings.stopAtUploadedGB,
                          })}
                        </span>
                      {/if}
                      {#if preset.settings.stopAtDownloadedEnabled}
                        <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                          {t('Stop @ {stopAtDownloadedGB} GB ↓', {
                            stopAtDownloadedGB: preset.settings.stopAtDownloadedGB,
                          })}
                        </span>
                      {/if}
                      {#if preset.settings.stopAtSeedTimeEnabled}
                        <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                          {t('Stop @ {stopAtSeedTimeHours}h', {
                            stopAtSeedTimeHours: preset.settings.stopAtSeedTimeHours,
                          })}
                        </span>
                      {/if}
                      {#if preset.settings.idleWhenNoLeechers}
                        <span class="px-2 py-1 bg-purple-500/20 text-purple-500 rounded">
                          {t('Idle: No Leechers')}
                        </span>
                      {/if}
                      {#if preset.settings.idleWhenNoSeeders}
                        <span class="px-2 py-1 bg-orange-500/20 text-orange-500 rounded">
                          {t('Idle: No Seeders')}
                        </span>
                      {/if}
                    </div>
                  </div>
                {/each}
              </div>
            {:else}
              <p class="mb-2.5 text-[0.6875rem] text-muted-foreground">
                {t(
                  'No custom presets yet. Save the current instance as a preset or import a preset file.'
                )}
              </p>
            {/if}

            <!-- Import/Export Section -->
            <div class="space-y-3 border border-dashed border-border p-3">
              <!-- Save current config -->
              <div>
                <h4 class="font-medium text-foreground mb-2">{t('Save Current as Preset')}</h4>
                <p class="mb-2 text-[0.6875rem] text-muted-foreground">
                  {t('Save the active instance configuration directly into your custom presets.')}
                </p>
                <button
                  type="button"
                  onclick={openSaveDialog}
                  class="cursor-pointer bg-primary px-2.5 py-1 text-[0.6875rem] font-medium text-primary-foreground transition-colors hover:bg-primary/90"
                >
                  <Save size={16} />
                  {t('Save Preset')}
                </button>
                {#if exportSuccess}
                  <p class="text-[0.6875rem] text-stat-upload">{exportSuccess}</p>
                {/if}
              </div>

              <!-- Export current config -->
              <div class="border-t border-border pt-4">
                <h4 class="font-medium text-foreground mb-2">{t('Export Current Config')}</h4>
                <p class="mb-2 text-[0.6875rem] text-muted-foreground">
                  {t(
                    'Save your current configuration as a JSON file that can be shared and imported.'
                  )}
                </p>
                <button
                  type="button"
                  onclick={openExportDialog}
                  class="cursor-pointer bg-primary px-2.5 py-1 text-[0.6875rem] font-medium text-primary-foreground transition-colors hover:bg-primary/90"
                >
                  <Download size={16} />
                  {t('Export Config')}
                </button>
              </div>

              <!-- Import preset -->
              <div class="border-t border-border pt-4">
                <h4 class="font-medium text-foreground mb-2">{t('Import Preset File')}</h4>
                <input
                  bind:this={fileInput}
                  type="file"
                  accept=".json"
                  class="hidden"
                  onchange={handleFileImport}
                />
                <button
                  type="button"
                  onclick={triggerImport}
                  class="cursor-pointer border border-border px-2.5 py-1 text-[0.6875rem] font-medium transition-colors hover:bg-muted"
                >
                  <Upload size={16} />
                  {t('Import Preset')}
                </button>
                {#if importError}
                  <p class="text-[0.6875rem] text-stat-leecher">{importError}</p>
                {/if}
                {#if importSuccess}
                  <p class="text-[0.6875rem] text-stat-upload">{importSuccess}</p>
                {/if}
              </div>
            </div>
          </div>
        </div>
      {:else if activeTab === 'tips'}
        <!-- Detection Tips Tab -->
        <div class="space-y-4">
          <p class="mb-2.5 text-[0.6875rem] text-muted-foreground">
            {t('Follow these guidelines to minimize the risk of detection by private trackers.')}
          </p>

          {#each DETECTION_TIPS as tip (tip.id)}
            <div class="border border-border p-3">
              <div class="flex flex-col gap-2">
                <div class="flex items-center justify-between gap-3">
                  <h3 class="font-semibold text-foreground">{tip.title}</h3>
                  <ImportanceBadge importance={tip.importance} class="px-2 py-1 text-xs" />
                </div>
                <p class="text-[0.6875rem] text-muted-foreground">{tip.description}</p>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  </BaseModal>
{/if}

<!-- Save Preset Dialog -->
{#if showSaveDialog}
  <BaseModal
    bind:open={showSaveDialog}
    onClose={() => (showSaveDialog = false)}
    titleId="save-dialog-title"
    maxWidthClass="max-w-md"
    panelClass="max-h-[85vh] flex flex-col"
  >
    <div class="flex items-center justify-between p-4 border-b border-border">
      <h3
        id="save-dialog-title"
        class="text-xs font-semibold uppercase tracking-wider text-foreground"
      >
        {t('Save preset')}
      </h3>
      <button
        onclick={() => (showSaveDialog = false)}
        class="p-1 flex h-6 w-6 items-center justify-center text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
        aria-label={t('Close dialog')}
      >
        <X size={18} />
      </button>
    </div>

    <div class="p-4 space-y-4">
      <div>
        <label
          for="save-preset-name"
          class="mb-1 block text-[0.625rem] uppercase tracking-wider text-muted-foreground"
        >
          {t('Preset Name')} <span class="text-stat-leecher">*</span>
        </label>
        <input
          id="save-preset-name"
          type="text"
          bind:value={exportPresetName}
          placeholder={t('e.g., My Tracker Config')}
          class="w-full h-8 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none"
        />
      </div>

      <div>
        <label
          for="save-preset-description"
          class="mb-1 block text-[0.625rem] uppercase tracking-wider text-muted-foreground"
        >
          {t('Description')} <span class="text-muted-foreground text-xs">{t('(optional)')}</span>
        </label>
        <textarea
          id="save-preset-description"
          bind:value={exportPresetDescription}
          placeholder={t('Describe what this preset is for...')}
          rows="2"
          class="w-full h-8 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none resize-none"
        ></textarea>
      </div>

      <label class="flex cursor-pointer items-start gap-2 text-xs text-foreground">
        <input
          type="checkbox"
          class="mt-0.5 h-3.5 w-3.5 accent-foreground"
          bind:checked={exportUseLatestVersion}
        />
        <span>
          {t('Always use the latest version of the client')}
          <span class="block text-[0.6875rem] text-muted-foreground">
            {t('Newest saved version when applied, or the default client if this one was deleted.')}
          </span>
        </span>
      </label>

      {#if exportError}
        <p class="text-sm text-stat-leecher">{exportError}</p>
      {/if}
    </div>

    <div class="flex justify-end gap-3 p-4 border-t border-border">
      <button
        type="button"
        onclick={() => (showSaveDialog = false)}
        class="cursor-pointer border border-border px-2.5 py-1 text-[0.6875rem] font-medium transition-colors hover:bg-muted"
      >
        {t('Cancel')}
      </button>
      <button
        type="button"
        onclick={() => savePreset(false)}
        class="cursor-pointer border border-border px-2.5 py-1 text-[0.6875rem] font-medium transition-colors hover:bg-muted"
      >
        {t('Save')}
      </button>
      <button
        type="button"
        onclick={() => savePreset(true)}
        class="cursor-pointer bg-primary px-2.5 py-1 text-[0.6875rem] font-semibold text-primary-foreground transition-colors hover:bg-primary/90"
      >
        {t('Save and Set Default')}
      </button>
    </div>
  </BaseModal>
{/if}

<ConfirmDialog
  bind:open={clientFallbackOpen}
  title={t('Client not available')}
  message={clientFallbackProblem ? describePresetClientProblem(clientFallbackProblem) : ''}
  kind="warning"
  cancelLabel={t('Cancel import')}
  confirmLabel={clientFallbackProblem?.kind === 'missing-version'
    ? t('Use latest version')
    : t('Use default client')}
  onCancel={() => answerClientFallback(false)}
  onConfirm={() => answerClientFallback(true)}
/>

<PresetEditorDialog
  bind:open={showEditDialog}
  preset={editingPreset}
  definitions={editorDefinitions}
  onSave={saveEditedPreset}
/>

<!-- Export Preset Dialog -->
{#if showExportDialog}
  <BaseModal
    bind:open={showExportDialog}
    onClose={() => (showExportDialog = false)}
    titleId="export-dialog-title"
    maxWidthClass="max-w-md"
    panelClass="max-h-[85vh] flex flex-col"
  >
    <!-- Header -->
    <div class="flex items-center justify-between p-4 border-b border-border">
      <h3
        id="export-dialog-title"
        class="text-xs font-semibold uppercase tracking-wider text-foreground"
      >
        {t('Export preset')}
      </h3>
      <button
        onclick={() => (showExportDialog = false)}
        class="p-1 flex h-6 w-6 items-center justify-center text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
        aria-label={t('Close dialog')}
      >
        <X size={18} />
      </button>
    </div>

    <!-- Content -->
    <div class="p-4 space-y-4">
      <div>
        <label
          for="preset-name"
          class="mb-1 block text-[0.625rem] uppercase tracking-wider text-muted-foreground"
        >
          {t('Preset Name')} <span class="text-stat-leecher">*</span>
        </label>
        <input
          id="preset-name"
          type="text"
          bind:value={exportPresetName}
          placeholder={t('e.g., My Tracker Config')}
          class="w-full h-8 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none"
        />
      </div>

      <div>
        <label
          for="preset-description"
          class="mb-1 block text-[0.625rem] uppercase tracking-wider text-muted-foreground"
        >
          {t('Description')} <span class="text-muted-foreground text-xs">{t('(optional)')}</span>
        </label>
        <textarea
          id="preset-description"
          bind:value={exportPresetDescription}
          placeholder={t('Describe what this preset is for...')}
          rows="2"
          class="w-full h-8 border border-input bg-background px-2.5 text-xs text-foreground focus:border-ring focus:outline-none resize-none"
        ></textarea>
      </div>

      <label class="flex cursor-pointer items-start gap-2 text-xs text-foreground">
        <input
          type="checkbox"
          class="mt-0.5 h-3.5 w-3.5 accent-foreground"
          bind:checked={exportUseLatestVersion}
        />
        <span>
          {t('Always use the latest version of the client')}
          <span class="block text-[0.6875rem] text-muted-foreground">
            {t('Newest saved version when applied, or the default client if this one was deleted.')}
          </span>
        </span>
      </label>

      {#if exportError}
        <p class="text-sm text-stat-leecher">{exportError}</p>
      {/if}
    </div>

    <!-- Footer -->
    <div class="flex justify-end gap-3 p-4 border-t border-border">
      <button
        type="button"
        onclick={() => (showExportDialog = false)}
        class="cursor-pointer border border-border px-2.5 py-1 text-[0.6875rem] font-medium transition-colors hover:bg-muted"
      >
        {t('Cancel')}
      </button>
      <button
        type="button"
        onclick={exportPreset}
        class="cursor-pointer bg-primary px-2.5 py-1 text-[0.6875rem] font-semibold text-primary-foreground transition-colors hover:bg-primary/90"
      >
        {t('Export')}
      </button>
    </div>
  </BaseModal>
{/if}
