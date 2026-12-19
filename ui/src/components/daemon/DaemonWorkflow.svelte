<script>
  // The SvelteFlow hooks used by the editor need a provider above it.
  import { SvelteFlowProvider } from '@xyflow/svelte';
  import '@xyflow/svelte/dist/style.css';
  import WorkflowEditor from './WorkflowEditor.svelte';

  let { source, onchange } = $props();
</script>

<SvelteFlowProvider>
  <WorkflowEditor {source} {onchange} />
</SvelteFlowProvider>
