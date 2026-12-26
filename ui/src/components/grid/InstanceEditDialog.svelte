<script>
  // The "Edit" dialog of the instances grid, for the instance of the detail page
  import { untrack } from 'svelte';
  import { api, getRunMode } from '$lib/api.js';
  import { t } from '$lib/i18n/index.js';
  import { instanceActions } from '$lib/core/instanceStore.js';
  import { gridActions, gridInstances } from '$lib/grid/gridStore.js';
  import { createBulkEditState } from '$lib/grid/gridBulkEdit.js';
  import GridBulkEditDialog from './GridBulkEditDialog.svelte';

  let { isOpen = $bindable(false), instance = null } = $props();

  let clientInfos = $state([]);
  let networkStatus = $state(null);
  let networkStatusError = $state(null);

  // The instance of when the dialog opened: its stats, updated all the time while it runs, would
  // reload the dialog and lose what was typed
  let target = $state.raw(null);
  let ids = $derived(target ? [String(target.id)] : []);
  let networkStatusConfigured = $derived(networkStatus?.configured !== false);

  async function refreshNetworkStatus() {
    networkStatusError = null;
    try {
      networkStatus = await api.getNetworkStatus();
    } catch (error) {
      networkStatus = null;
      networkStatusError = error.message || t('Failed to fetch');
    }
  }

  async function refreshClientInfos() {
    try {
      clientInfos = (await api.getClientInfos()) || [];
    } catch {
      clientInfos = [];
    }
  }

  // Before the dialog itself reads it
  $effect.pre(() => {
    if (isOpen) target = untrack(() => instance);
  });

  $effect(() => {
    if (!isOpen) return;
    refreshClientInfos();
    refreshNetworkStatus();
  });

  async function apply(entries, mergedInstances = []) {
    const result = await api.bulkUpdateConfigs(entries);
    if (result?.failed?.length > 0) {
      throw new Error(result.failed[0]?.error || t('Failed to update selected instances.'));
    }

    // Only the settings go back to the store: its running state and timers stay as they are
    for (const merged of mergedInstances) {
      const settings = Object.values(createBulkEditState([merged]).sections).flatMap(section =>
        Object.keys(section.value ?? {})
      );
      instanceActions.updateInstance(
        target.id,
        Object.fromEntries(settings.filter(key => key in merged).map(key => [key, merged[key]]))
      );
    }
    await gridActions.fetchSummaries();
  }
</script>

<GridBulkEditDialog
  bind:isOpen
  selectedIds={ids}
  selectedSummaries={$gridInstances.filter(summary => String(summary.id) === ids[0])}
  fallbackInstances={target ? [target] : []}
  clients={clientInfos.map(c => ({ id: c.id, name: c.name }))}
  clientVersions={Object.fromEntries(clientInfos.map(c => [c.id, c.versions]))}
  clientDefaultPorts={Object.fromEntries(clientInfos.map(c => [c.id, c.default_port]))}
  currentForwardedPort={networkStatus?.forwarded_port ?? networkStatus?.forwardedPort ?? null}
  vpnPortSyncVisible={true}
  {networkStatusConfigured}
  vpnPortSyncEnabled={networkStatusConfigured && (networkStatus?.vpn_port_sync_enabled ?? true)}
  {networkStatusError}
  isServerMode={getRunMode() === 'server'}
  onApply={apply}
/>
