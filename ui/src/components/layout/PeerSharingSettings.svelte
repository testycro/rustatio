<script>
  // Hidden options, shown by ten quick clicks on the level of the "Use a VPN" detection tip
  import { api } from '$lib/api.js';
  import { t } from '$lib/i18n/index.js';
  import Checkbox from '$lib/components/ui/checkbox.svelte';
  import { AlertTriangle } from '@lucide/svelte';

  let { unlocked = false } = $props();

  let sharing = $state({ pex: false, dht: false, all_trackers: false });
  let loaded = $state(false);
  let error = $state('');
  let panel = $state(null);

  // An option that is enabled is never hidden
  let visible = $derived(loaded && (unlocked || sharing.pex || sharing.dht));

  const OPTIONS = [
    {
      key: 'pex',
      title: t('Exchange peers (PEX)'),
      description: t(
        'Peers that connect to you receive the addresses of the other peers given by the tracker, and find more people.'
      ),
    },
    {
      key: 'all_trackers',
      needs: 'pex',
      title: t('Announce to every tracker of the list'),
      description: t(
        'Brings together by PEX the peers of all the trackers of a public torrent, not only of the first one. Private torrents are left out. udp:// trackers are not contacted when a proxy is set.'
      ),
    },
    {
      key: 'dht',
      title: t('Relay the DHT'),
      description: t(
        'Helps the shared directory of public torrents: answers the searches of other clients. Your own torrents are never announced there.'
      ),
    },
  ];

  async function load() {
    try {
      const saved = await api.getPeerSharing();
      if (!saved) return;
      sharing = saved;
      loaded = true;
    } catch (e) {
      console.warn('Failed to load the peer sharing options:', e);
    }
  }
  load();

  async function change(key, enabled) {
    const previous = sharing;
    sharing = { ...sharing, [key]: enabled };
    // An option is of no use without the one it needs
    for (const option of OPTIONS) {
      if (option.needs && !sharing[option.needs]) sharing[option.key] = false;
    }
    error = '';
    try {
      await api.setPeerSharing(sharing);
    } catch (e) {
      sharing = previous;
      error = e?.message || String(e);
    }
  }

  export function reveal() {
    panel?.scrollIntoView({ behavior: 'smooth', block: 'center' });
  }

  $effect(() => {
    if (panel && unlocked) reveal();
  });
</script>

{#if visible}
  <div bind:this={panel} class="space-y-3 border border-border p-3">
    <h3 class="text-xs font-semibold text-foreground">{t('Peer sharing')}</h3>

    <div
      class="flex gap-2 border border-stat-ratio/40 bg-stat-ratio/10 p-2 text-[0.6875rem] leading-4 text-foreground"
    >
      <AlertTriangle size={14} class="mt-0.5 shrink-0 text-stat-ratio" />
      <div class="space-y-1">
        <p>
          <strong>{t('Private torrents are not excluded from PEX.')}</strong>
          {t(
            'Private trackers forbid sharing their peers this way: PEX gives the addresses of their members to anyone who connects, and can get you banned.'
          )}
        </p>
        <p>
          {t(
            'The DHT makes your IP address public: use a VPN. It does not start when a proxy is set, because it cannot go through it.'
          )}
        </p>
      </div>
    </div>

    {#each OPTIONS as option (option.key)}
      {@const disabled = Boolean(option.needs) && !sharing[option.needs]}
      <label
        class="flex items-start gap-2 {option.needs ? 'ml-6' : ''} {disabled
          ? 'opacity-50'
          : 'cursor-pointer'}"
      >
        <Checkbox
          id="peer-sharing-{option.key}"
          class="mt-0.5"
          checked={sharing[option.key]}
          {disabled}
          onchange={enabled => change(option.key, enabled)}
        />
        <span>
          <span class="block text-xs text-foreground">{option.title}</span>
          <span class="block text-[0.625rem] leading-4 text-muted-foreground">
            {option.description}
          </span>
        </span>
      </label>
    {/each}

    <p class="text-[0.625rem] leading-4 text-muted-foreground">
      {t(
        'Works while a torrent is running, on its port: TCP must be open for PEX, UDP for the DHT.'
      )}
    </p>
    <p class="text-xs text-destructive" aria-live="polite">{error}</p>
  </div>
{/if}
