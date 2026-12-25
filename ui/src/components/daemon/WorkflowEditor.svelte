<script>
  // Workflow view of the daemon rules: blocks on a canvas, see lib/daemon/workflow.js.
  // `source` is the rules text it starts from; `onchange({ text, issues })` reports the rules
  // the graph stands for after every change.
  import { setContext, untrack } from 'svelte';
  import { SvelteFlow, Background, Controls, MiniMap, useSvelteFlow } from '@xyflow/svelte';
  import {
    Copy,
    LayoutGrid,
    Maximize2,
    Minimize2,
    Plus,
    Redo2,
    Trash2,
    TriangleAlert,
    Undo2,
    X,
    CircleCheck,
  } from '@lucide/svelte';
  import { t } from '$lib/daemon/i18n.svelte.js';
  import {
    ACTIONS,
    CONFIG_KEYS,
    FIELDS,
    OPERATORS,
    isSimpleAction,
    withCurrent,
  } from '$lib/daemon/rules.js';
  import {
    COLUMN,
    LANE,
    START_ID,
    canConnect,
    connect,
    createAction,
    createAtom,
    graphToRules,
    impact,
    insertOnLink,
    layout,
    nextId,
    firstRules,
    rulesToGraph,
  } from '$lib/daemon/workflow.js';
  import {
    WATCH_ATOM_OPERATORS,
    WATCH_DIALECT,
    createWatchAction,
    createWatchAtom,
    watchSummary,
  } from '$lib/daemon/watchWorkflow.js';
  import { WATCH_ACTIONS, WATCH_FIELDS } from '$lib/daemon/watchRules.js';
  import { btn, field } from '$lib/daemon/ui.js';
  import WatchActionPanel from './WatchActionPanel.svelte';
  import WorkflowBlock from './WorkflowBlock.svelte';
  import WorkflowEdge from './WorkflowEdge.svelte';
  import { blockIcon, toneClass } from './workflowIcons.js';

  // `profile`: 'daemon' (rules.txt) or 'watcher' (watcher_rules.txt)
  let { source, onchange, profile = 'daemon' } = $props();
  const watcher = untrack(() => profile === 'watcher');
  const dialect = watcher ? WATCH_DIALECT : undefined;
  const fields = watcher ? WATCH_FIELDS : FIELDS;
  const operators = watcher ? WATCH_ATOM_OPERATORS : OPERATORS;
  const actions = watcher ? WATCH_ACTIONS : ACTIONS;
  const newAction = watcher ? createWatchAction : createAction;
  const newAtom = watcher ? createWatchAtom : () => createAtom();

  const { screenToFlowPosition, fitView } = useSvelteFlow();
  const initial = untrack(() => rulesToGraph(source, dialect));
  const nodeTypes = { block: WorkflowBlock };
  const edgeTypes = { rule: WorkflowEdge };

  let nodes = $state.raw(initial.nodes);
  let edges = $state.raw(initial.edges);
  let past = $state.raw([]);
  let future = $state.raw([]);
  let fullscreen = $state(false);
  let hoverLink = $state('');
  let notice = $state('');

  let result = $derived(graphToRules(nodes, edges, dialect));
  let issueById = $derived(new Map(result.issues.map(issue => [issue.id, issue.key])));
  let selectedNodes = $derived(nodes.filter(n => n.selected));
  let selectedEdges = $derived(edges.filter(e => e.selected));
  let current = $derived(
    selectedNodes.length === 1 && !selectedEdges.length ? selectedNodes[0] : null
  );
  let risks = $derived(watcher ? {} : impact(nodes));
  let ruleCount = $derived(Object.keys(result.order).length);

  // Blocks from the start to the selected one: their links stand out
  let path = $derived.by(() => {
    const parents = new Map(edges.map(e => [e.target, e.source]));
    const ids = new Set();
    for (let id = current?.id; id && !ids.has(id); id = parents.get(id)) ids.add(id);
    return ids;
  });
  let actionTones = $derived(
    new Map(nodes.filter(n => n.data.kind === 'action').map(n => [n.id, toneClass(n.data)]))
  );

  setContext('daemonWorkflow', {
    edgeTone: target => actionTones.get(target) ?? '',
    onPath: target => path.has(target),
    issue: id => issueById.get(id),
    order: id => result.order[id],
    summary: watcher ? watchSummary : null,
    start: watcher ? 'wf_start_log' : 'wf_start',
  });

  $effect(() => {
    onchange?.({ text: result.text, issues: result.issues });
  });

  const PALETTE = [
    { group: 'wf_palette_cond', kind: 'cond', label: 'wf_cond' },
    { group: 'wf_palette_cond', kind: 'and', label: 'wf_and', short: 'wf_and_short' },
    { group: 'wf_palette_cond', kind: 'or', label: 'wf_or', short: 'wf_or_short' },
    { group: 'wf_palette_cond', kind: 'expr', label: 'wf_expr' },
    ...actions.map(action => ({ group: 'wf_palette_act', kind: 'action', action })),
  ];

  function dataFor(item) {
    if (item.kind === 'cond') return { kind: 'cond', atom: newAtom() };
    if (item.kind === 'and' || item.kind === 'or') {
      return {
        kind: item.kind,
        items: watcher
          ? [newAtom(), createAtom('log.level', '~', 'WARN')]
          : [createAtom('stats.ratio', '>=', '2'), createAtom('stats.leechers', '>', '0')],
      };
    }
    if (item.kind === 'expr') return { kind: 'expr', text: '' };
    return newAction(item.action);
  }

  // ---- History -------------------------------------------------------------------------

  function remember() {
    past = [...past.slice(-49), { nodes, edges }];
    future = [];
    notice = '';
  }

  function restore(undo) {
    const stack = undo ? past : future;
    const saved = stack.at(-1);
    if (!saved) return;
    const now = { nodes, edges };
    past = undo ? past.slice(0, -1) : [...past, now];
    future = undo ? [...future, now] : future.slice(0, -1);
    ({ nodes, edges } = saved);
  }

  // ---- Blocks --------------------------------------------------------------------------

  function freePosition(point) {
    // A block is 250px wide and at most ~120px high
    const taken = p =>
      nodes.some(n => Math.abs(n.position.x - p.x) < 250 && Math.abs(n.position.y - p.y) < 120);
    while (taken(point)) point = { ...point, y: point.y + LANE };
    return point;
  }

  function selectOnly(id) {
    nodes = nodes.map(n => ({ ...n, selected: n.id === id }));
    if (edges.some(e => e.selected)) edges = edges.map(e => ({ ...e, selected: false }));
  }

  function add(item, position = null, link = null) {
    const data = dataFor(item);
    if (link && data.kind === 'action') {
      notice = 'wf_err_dead_end';
      return;
    }
    remember();
    const id = nextId();
    let point;
    if (link) {
      const from = nodes.find(n => n.id === link.source).position;
      const to = nodes.find(n => n.id === link.target).position;
      point = freePosition({ x: (from.x + to.x) / 2, y: (from.y + to.y) / 2 + LANE / 2 });
      edges = insertOnLink(edges, link, id);
    } else if (position) {
      point = position; // dropped: exactly where the user let go
    } else {
      // After the selected block (or the start), below its other children
      const parent =
        current && current.data.kind !== 'action' ? current : nodes.find(n => n.id === START_ID);
      const siblings = edges
        .filter(e => e.source === parent.id)
        .map(e => nodes.find(n => n.id === e.target)?.position.y ?? parent.position.y);
      point = freePosition({
        x: parent.position.x + COLUMN,
        y: siblings.length ? Math.max(...siblings) + LANE : parent.position.y,
      });
      edges = connect(edges, parent.id, id);
    }
    nodes = [...nodes, { id, type: 'block', position: point, data, deletable: true }];
    selectOnly(id);
  }

  function duplicate() {
    if (!current || current.data.kind === 'start') return;
    remember();
    const id = nextId();
    const copy = structuredClone($state.snapshot(current.data));
    const point = freePosition({ x: current.position.x, y: current.position.y + LANE });
    nodes = [...nodes, { id, type: 'block', position: point, data: copy, deletable: true }];
    const parent = edges.find(e => e.target === current.id)?.source;
    if (parent) edges = connect(edges, parent, id);
    selectOnly(id);
  }

  function removeSelected() {
    const ids = new Set(selectedNodes.filter(n => n.id !== START_ID).map(n => n.id));
    const links = new Set(selectedEdges.map(e => e.id));
    if (!ids.size && !links.size) return;
    remember();
    nodes = nodes.filter(n => !ids.has(n.id));
    edges = edges.filter(e => !links.has(e.id) && !ids.has(e.source) && !ids.has(e.target));
  }

  function edit(changes) {
    const id = current?.id;
    nodes = nodes.map(n => (n.id === id ? { ...n, data: { ...n.data, ...changes } } : n));
  }

  /** Edits one comparison; it is then written from its fields, no longer from its old text. */
  function editAtom(index, changes) {
    const data = current.data;
    if (data.kind === 'cond') {
      edit({ atom: { ...data.atom, ...changes, raw: undefined } });
    } else {
      edit({
        items: data.items.map((atom, i) =>
          i === index ? { ...atom, ...changes, raw: undefined } : atom
        ),
      });
    }
  }

  function tidy() {
    remember();
    ({ nodes, edges } = layout(nodes, edges));
    fitView({ padding: '5%', duration: 200 });
  }

  function focusIssue(issue) {
    selectOnly(issue.id);
    const target = nodes.find(n => n.id === issue.id);
    if (target) fitView({ nodes: [target], maxZoom: 1.1, duration: 200 });
  }

  // ---- Delete targets ------------------------------------------------------------------

  const DELETE_TARGETS = ['instance', 'watchfile', 'archive'];
  function deleteTargets(text) {
    return DELETE_TARGETS.filter(target => (text ?? '').includes(target));
  }
  function toggleDeleteTarget(target, on) {
    remember();
    const chosen = new Set(deleteTargets(current.data.text));
    if (on) chosen.add(target);
    else chosen.delete(target);
    edit({ text: DELETE_TARGETS.filter(x => chosen.has(x)).join(',') });
  }

  // ---- Canvas events -------------------------------------------------------------------

  function linkAt(event) {
    return (
      document
        .elementsFromPoint(event.clientX, event.clientY)
        .find(el => el.matches('.dm-wf .svelte-flow__edge-interaction'))
        ?.closest('[data-id]')?.dataset.id ?? ''
    );
  }

  /** Highlights the link a dragged block would be inserted into. */
  function setHover(id) {
    if (id === hoverLink) return;
    hoverLink = id;
    edges = edges.map(e => {
      const hovered = e.id === id;
      return hovered === (e.class === 'wf-hover') ? e : { ...e, class: hovered ? 'wf-hover' : '' };
    });
  }

  function drop(event) {
    event.preventDefault();
    setHover('');
    const index = event.dataTransfer.getData('application/x-rustatio-block');
    const item = PALETTE[Number(index)];
    if (!index || !item) return;
    const link = edges.find(e => e.id === linkAt(event));
    add(item, screenToFlowPosition({ x: event.clientX, y: event.clientY }), link ?? null);
  }

  function beforeConnect(connection) {
    if (canConnect(nodes, edges, connection.source, connection.target)) {
      remember();
      edges = connect(edges, connection.source, connection.target);
    }
    return null;
  }

  async function beforeDelete({ nodes: doomed }) {
    if (doomed.some(n => n.id === START_ID)) return false;
    remember();
    return true;
  }

  function keydown(event) {
    if (event.defaultPrevented) return;
    if (event.key === 'Escape' && fullscreen) {
      fullscreen = false;
      return;
    }
    if (event.target.closest?.('input,textarea,select,[contenteditable]')) return;
    if (!event.target.closest?.('.dm-wf')) return;
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'z') {
      event.preventDefault();
      restore(!event.shiftKey);
    } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'y') {
      event.preventDefault();
      restore(false);
    }
  }

  const label = 'text-[0.6875rem] font-semibold uppercase tracking-wider text-muted-foreground';
</script>

<svelte:window onkeydown={keydown} />

<div class="dm-wf flex flex-col border border-border bg-background" class:dm-wf-full={fullscreen}>
  <!-- Toolbar -->
  <div class="flex flex-wrap items-center gap-1.5 border-b border-border p-1.5">
    <button
      type="button"
      class={btn}
      disabled={!past.length}
      onclick={() => restore(true)}
      title={t('wf_undo')}
      aria-label={t('wf_undo')}
    >
      <Undo2 size={12} />
    </button>
    <button
      type="button"
      class={btn}
      disabled={!future.length}
      onclick={() => restore(false)}
      title={t('wf_redo')}
      aria-label={t('wf_redo')}
    >
      <Redo2 size={12} />
    </button>
    <button type="button" class={btn} onclick={tidy}>
      <LayoutGrid size={12} />
      {t('wf_tidy')}
    </button>
    <button type="button" class="{btn} ml-auto" onclick={() => (fullscreen = !fullscreen)}>
      {#if fullscreen}<Minimize2 size={12} />{t('wf_exit_fullscreen')}{:else}<Maximize2
          size={12}
        />{t('wf_fullscreen')}{/if}
    </button>
  </div>

  <div class="dm-wf-main">
    <!-- Palette -->
    <aside class="dm-wf-side border-r border-border" aria-label={t('wf_palette_cond')}>
      {#each ['wf_palette_cond', 'wf_palette_act'] as group (group)}
        <div class="{label} mb-1 mt-2 first:mt-0">{t(group)}</div>
        {#each PALETTE as item, index (index)}
          {#if item.group === group}
            {@const Icon = blockIcon(item)}
            <button
              type="button"
              draggable="true"
              class="dm-wf-tool {toneClass(item)}"
              ondragstart={event =>
                event.dataTransfer.setData('application/x-rustatio-block', String(index))}
              ondragend={() => setHover('')}
              onclick={() => add(item)}
            >
              <span class="wf-chip"><Icon size={13} aria-hidden="true" /></span>
              <span class="truncate" title={item.kind === 'action' ? item.action : t(item.label)}>
                {item.kind === 'action' ? item.action : t(item.short ?? item.label)}
              </span>
            </button>
          {/if}
        {/each}
      {/each}
    </aside>

    <!-- Canvas -->
    <section
      class="dm-wf-canvas"
      aria-label="Workflow"
      ondragover={event => {
        event.preventDefault();
        setHover(linkAt(event));
      }}
      ondragleave={() => setHover('')}
      ondrop={drop}
    >
      <SvelteFlow
        bind:nodes
        bind:edges
        {nodeTypes}
        {edgeTypes}
        fitView
        fitViewOptions={{ padding: '4%', maxZoom: 1, nodes: firstRules(initial.nodes) }}
        minZoom={0.15}
        deleteKey={['Delete', 'Backspace']}
        isValidConnection={c => canConnect(nodes, edges, c.source, c.target)}
        onbeforeconnect={beforeConnect}
        onbeforedelete={beforeDelete}
        onnodedragstart={remember}
        defaultEdgeOptions={{ type: 'rule' }}
      >
        <Background gap={20} />
        <Controls showLock={false} />
        <MiniMap
          width={140}
          height={90}
          nodeClass={n => toneClass(n.data)}
          nodeBorderRadius={20}
          pannable
          zoomable
        />
      </SvelteFlow>
    </section>

    <!-- Properties -->
    <aside class="dm-wf-side border-l border-border" aria-label={t('wf_props')}>
      <div class="{label} mb-2">{t('wf_props')}</div>
      {#if selectedNodes.length + selectedEdges.length > 1}
        <p class="mb-2 text-xs">
          {t('wf_selected', { n: selectedNodes.length + selectedEdges.length })}
        </p>
        <button type="button" class="{btn} w-full" onclick={removeSelected}>
          <Trash2 size={12} />{t('wf_remove')}
        </button>
      {:else if selectedEdges.length === 1 && !selectedNodes.length}
        <button type="button" class="{btn} w-full" onclick={removeSelected}>
          <Trash2 size={12} />{t('wf_remove')}
        </button>
      {:else if !current}
        <p class="text-xs text-muted-foreground">{t('wf_select_hint')}</p>
        <p class="mt-2 text-xs text-muted-foreground">
          {t(watcher ? 'wf_start_hint_log' : 'wf_start_hint')}
        </p>
        <p class="mt-2 text-xs text-muted-foreground">{t('wf_hint')}</p>
      {:else}
        {@const data = current.data}
        {#if issueById.get(current.id)}
          <p class="mb-2 flex items-start gap-1 text-xs text-stat-danger">
            <TriangleAlert size={12} class="mt-0.5 shrink-0" />{t(issueById.get(current.id))}
          </p>
        {/if}

        {#if data.kind === 'start'}
          <p class="text-xs text-muted-foreground">
            {t(watcher ? 'wf_start_hint_log' : 'wf_start_hint')}
          </p>
        {:else if data.kind === 'cond' || data.kind === 'and' || data.kind === 'or'}
          {#if data.kind !== 'cond'}
            <label class="mb-2 block text-xs">
              {t('wf_group_kind')}
              <select
                class="{field} mt-1 w-full"
                value={data.kind}
                onchange={e => {
                  remember();
                  edit({ kind: e.currentTarget.value });
                }}
              >
                <option value="and">{t('wf_and')}</option>
                <option value="or">{t('wf_or')}</option>
              </select>
            </label>
            <div class="{label} mb-1">{t('wf_items')}</div>
          {/if}
          {#each data.kind === 'cond' ? [data.atom] : data.items as atom, index (index)}
            {#if index > 0}
              <div class="my-1 text-center text-[0.6875rem] font-semibold text-muted-foreground">
                {data.kind === 'or' ? 'OR' : 'AND'}
              </div>
            {/if}
            <div class="space-y-1 border border-border p-1.5">
              <div class="flex items-center gap-1">
                <select
                  class="{field} min-w-0 flex-1"
                  aria-label={t('wf_field')}
                  value={atom.field}
                  onchange={e => {
                    remember();
                    editAtom(index, { field: e.currentTarget.value });
                  }}
                >
                  {#each withCurrent(fields, atom.field) as name (name)}
                    <option value={name}>{name}</option>
                  {/each}
                </select>
                {#if data.kind !== 'cond'}
                  <button
                    type="button"
                    class="p-1 text-muted-foreground hover:text-stat-danger disabled:opacity-40 cursor-pointer"
                    disabled={data.items.length <= 1}
                    aria-label={t('btn_del')}
                    title={t('btn_del')}
                    onclick={() => {
                      remember();
                      edit({ items: data.items.filter((_, i) => i !== index) });
                    }}
                  >
                    <X size={12} />
                  </button>
                {/if}
              </div>
              <div class="flex items-center gap-1">
                <select
                  class={field}
                  aria-label={t('wf_op')}
                  value={atom.op}
                  onchange={e => {
                    remember();
                    editAtom(index, { op: e.currentTarget.value });
                  }}
                >
                  {#each withCurrent(operators, atom.op) as op (op)}
                    <option value={op}>{op}</option>
                  {/each}
                </select>
                <input
                  type="text"
                  class="{field} min-w-0 flex-1"
                  aria-label={t('wf_value')}
                  placeholder={atom.op === ':' ? t('ph_ex') : t('ph_val_only')}
                  value={atom.val}
                  onfocus={remember}
                  oninput={e => editAtom(index, { val: e.currentTarget.value })}
                />
              </div>
            </div>
          {/each}
          {#if data.kind !== 'cond'}
            <button
              type="button"
              class="{btn} mt-2 w-full"
              onclick={() => {
                remember();
                edit({
                  items: [...data.items, watcher ? newAtom() : createAtom('tags', '!=', 'TAG')],
                });
              }}
            >
              <Plus size={12} />{t('wf_add_item')}
            </button>
          {/if}
        {:else if data.kind === 'expr'}
          <p class="mb-1 text-xs text-muted-foreground">{t('wf_expr_hint')}</p>
          <textarea
            class="{field} h-auto w-full resize-y py-1 font-mono"
            rows="5"
            spellcheck="false"
            value={data.text}
            onfocus={remember}
            oninput={e => edit({ text: e.currentTarget.value.replace(/\n/g, ' ') })}></textarea>
        {:else if data.kind === 'action' && watcher}
          <WatchActionPanel {data} {edit} {remember} />
        {:else if data.kind === 'action'}
          <label class="mb-2 block text-xs">
            {t('wf_action')}
            <select
              class="{field} dm-tone dm-act-{data.action} mt-1 w-full font-semibold uppercase"
              value={data.action}
              onchange={e => {
                remember();
                const fresh = createAction(e.currentTarget.value);
                edit({ action: fresh.action, text: fresh.text });
              }}
            >
              {#each withCurrent(ACTIONS, data.action) as action (action)}
                <option value={action}>{action}</option>
              {/each}
            </select>
          </label>
          {#if isSimpleAction(data.action)}
            <p class="text-xs italic text-muted-foreground">{t('no_params')}</p>
          {:else if data.action === 'update'}
            <div class="space-y-1">
              <select
                class="{field} w-full"
                value={data.conf}
                onchange={e => {
                  remember();
                  edit({ conf: e.currentTarget.value });
                }}
              >
                {#each withCurrent(CONFIG_KEYS, data.conf) as key (key)}
                  <option value={key}>{key}</option>
                {/each}
              </select>
              <input
                type="text"
                list="daemon-default-config-list"
                class="{field} w-full"
                placeholder={t('ph_val')}
                value={data.value}
                onfocus={remember}
                oninput={e => edit({ value: e.currentTarget.value })}
              />
            </div>
          {:else if data.action === 'delete'}
            <div class="{label} mb-1">{t('wf_del_targets')}</div>
            {#each [['instance', 'wf_del_instance'], ['watchfile', 'wf_del_watchfile'], ['archive', 'wf_del_archive']] as [target, text] (target)}
              <label class="flex items-center gap-2 py-0.5 text-xs">
                <input
                  type="checkbox"
                  checked={deleteTargets(data.text).includes(target)}
                  onchange={e => toggleDeleteTarget(target, e.currentTarget.checked)}
                />
                {t(text)}
              </label>
            {/each}
          {:else}
            <input
              type="text"
              class="{field} w-full"
              placeholder={t('ph_param')}
              value={data.text}
              onfocus={remember}
              oninput={e => edit({ text: e.currentTarget.value })}
            />
          {/if}
        {/if}

        {#if data.kind !== 'start'}
          <div class="mt-3 flex gap-1.5">
            <button type="button" class="{btn} flex-1" onclick={duplicate}>
              <Copy size={12} />{t('wf_duplicate')}
            </button>
            <button type="button" class="{btn} flex-1" onclick={removeSelected}>
              <Trash2 size={12} />{t('wf_remove')}
            </button>
          </div>
        {/if}
      {/if}
    </aside>
  </div>

  <!-- Status -->
  <div
    class="flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-border px-2 py-1.5 text-xs"
  >
    {#if result.issues.length}
      <span class="flex items-center gap-1 text-stat-danger">
        <TriangleAlert size={12} />{t('wf_issues', { n: result.issues.length })}
      </span>
      <button
        type="button"
        class="text-stat-danger underline cursor-pointer"
        onclick={() => focusIssue(result.issues[0])}
      >
        {t(result.issues[0].key)}
      </button>
    {:else}
      <span class="flex items-center gap-1 text-stat-upload">
        <CircleCheck size={12} />{t('wf_ok', { n: ruleCount })}
      </span>
    {/if}
    {#if notice}<span class="text-stat-danger">{t(notice)}</span>{/if}
    {#if initial.comments}<span class="text-muted-foreground">{t('wf_warn_comments')}</span>{/if}
    {#if initial.skipped}
      <span class="text-stat-ratio">{t('wf_warn_skipped', { n: initial.skipped })}</span>
    {/if}
    {#if risks.instance}<strong class="dm-act-delete" style="color: var(--tone)">
        {t('wf_impact_instance')}
      </strong>{/if}
    {#if risks.file}<strong class="dm-act-delete" style="color: var(--tone)">
        {t('wf_impact_file')}
      </strong>{/if}
    <span class="ml-auto text-muted-foreground">{nodes.length} · {edges.length}</span>
  </div>
</div>
