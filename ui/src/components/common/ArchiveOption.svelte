<script>
  import { archiveSettings } from '$lib/core/archiveSettings.js';
  import ArchiveFields from './ArchiveFields.svelte';

  let { idPrefix = 'archive' } = $props();
</script>

<ArchiveFields
  {idPrefix}
  class="mt-3"
  bind:enabled={$archiveSettings.enabled}
  bind:dir={$archiveSettings.dir}
/>
