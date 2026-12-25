<script>
  // Link of the workflow view: it takes the color of the action it leads to, and stands out when
  // it is on the path of the selected block.
  import { getContext } from 'svelte';
  import { BaseEdge, getSmoothStepPath } from '@xyflow/svelte';

  let {
    id,
    target,
    sourceX,
    sourceY,
    sourcePosition,
    targetX,
    targetY,
    targetPosition,
    interactionWidth,
  } = $props();
  const workflow = getContext('daemonWorkflow');

  let path = $derived(
    getSmoothStepPath({
      sourceX,
      sourceY,
      sourcePosition,
      targetX,
      targetY,
      targetPosition,
      borderRadius: 10,
    })[0]
  );
</script>

<BaseEdge
  {id}
  {path}
  {interactionWidth}
  class={['wf-edge', workflow.edgeTone(target), workflow.onPath(target) && 'wf-edge-path']}
/>
