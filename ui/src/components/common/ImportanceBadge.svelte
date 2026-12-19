<script>
  import { cn } from '$lib/core/utils.js';
  import { importanceColor, importanceLabel } from '$lib/stats/detectionTips.js';

  // Level of a detection tip (critical, high, medium): same label and colors everywhere.
  let { importance, class: className = '' } = $props();
</script>

<span
  class={cn(
    'inline-flex flex-shrink-0 items-center rounded normal-case tracking-normal px-2 py-0.5 text-[0.6875rem] font-semibold',
    importanceColor(importance),
    className
  )}
>
  {importanceLabel(importance)}
</span>
