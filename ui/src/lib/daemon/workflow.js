// Rules <-> graph conversion for the workflow view of the daemon rules editor.
// Pure module (no browser or Svelte imports) so it can be tested with `node --test`.
//
// The graph is a tree rooted at the "each cycle" block. Every path from the root to an action
// block is one rule: the condition blocks met on the way are joined with AND, in that order.
// Rules run from top to bottom: the children of a block are ordered by their vertical position.
//
// Block kinds (node.data.kind):
//   start  : the root, one per graph
//   cond   : one comparison        { atom }
//   and/or : a group of comparisons { items: [atom] }
//   expr   : free condition text   { text } (anything the blocks above cannot show: NOT, nested
//            parentheses, mixed AND/OR)
//   action : { action, conf, value, text } (same fields as the list view, see rules.js)
// An atom is { field, op, val, raw }: `raw` keeps the original text of a comparison that was
// never edited, so that saving does not rewrite it.
//
// Everything about conditions is shared by the editors of the daemon rules and of the watcher
// rules. What differs is the rest of the line and the check of the action blocks: a dialect
// `{ parseLine, formatLine, actionIssue }` (the daemon one is DAEMON_DIALECT, the default).

import { createRule, isSimpleAction } from './rules.js';

export const START_ID = 'start';
export const COLUMN = 290;
export const LANE = 140;

const ATOM_REGEX = /^([A-Za-z_][A-Za-z0-9_.]*)\s*(<=|>=|!=|:|=|<|>|~)\s*(.+)$/s;

let sequence = 0;
export const nextId = () => `n${++sequence}`;

// ---------------------------------------------------------------------------------------------
// Condition text
// ---------------------------------------------------------------------------------------------

/** Splits on AND / OR outside quotes and parentheses. `null` when the text is unbalanced. */
export function splitTopLevel(text) {
  const atoms = [];
  const ops = [];
  let depth = 0;
  let quote = '';
  let start = 0;
  let i = 0;
  while (i < text.length) {
    const ch = text[i];
    if (quote) {
      if (ch === quote) quote = '';
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '(') {
      depth++;
    } else if (ch === ')') {
      depth--;
      if (depth < 0) return null;
    } else if (depth === 0 && /\s/.test(ch)) {
      const match = /^\s+(AND|OR)(?=\s)\s*/i.exec(text.slice(i));
      if (match) {
        atoms.push(text.slice(start, i).trim());
        ops.push(match[1].toUpperCase());
        i += match[0].length;
        start = i;
        continue;
      }
    }
    i++;
  }
  if (quote || depth !== 0) return null;
  atoms.push(text.slice(start).trim());
  return atoms.some(atom => !atom) ? null : { atoms, ops };
}

/** Whole text wrapped in one pair of parentheses: its inside, otherwise `null`. */
function unwrap(text) {
  if (!text.startsWith('(') || !text.endsWith(')')) return null;
  const inner = text.slice(1, -1);
  return splitTopLevel(inner) ? inner.trim() : null;
}

function hasParensOutsideQuotes(text) {
  let quote = '';
  for (const ch of text) {
    if (quote) {
      if (ch === quote) quote = '';
    } else if (ch === '"' || ch === "'") quote = ch;
    else if (ch === '(' || ch === ')') return true;
  }
  return false;
}

/** One comparison (`stats.ratio >= 2`), or `null` when the text is something else. */
export function parseAtom(text) {
  const raw = text.trim();
  if (/^not\s/i.test(raw) || hasParensOutsideQuotes(raw)) return null;
  const match = ATOM_REGEX.exec(raw);
  if (!match) return null;
  return { field: match[1], op: match[2], val: match[3].trim(), raw };
}

export function createAtom(field = 'stats.ratio', op = '>=', val = '2') {
  return { field, op, val, raw: undefined };
}

export function formatAtom(atom) {
  if (atom.raw) return atom.raw;
  return atom.op === ':' ? `${atom.field}: ${atom.val}` : `${atom.field} ${atom.op} ${atom.val}`;
}

/** Condition text -> condition blocks data (in order). */
export function conditionToBlocks(condition) {
  const text = condition.trim();
  const split = splitTopLevel(text);
  if (!split) return [{ kind: 'expr', text }];

  const { atoms, ops } = split;
  if (ops.every(op => op === 'AND')) {
    const blocks = [];
    let run = [];
    const flush = () => {
      if (run.length === 1) blocks.push({ kind: 'cond', atom: run[0] });
      else if (run.length > 1) blocks.push({ kind: 'and', items: run });
      run = [];
    };
    for (const piece of atoms) {
      const atom = parseAtom(piece);
      if (atom) {
        run.push(atom);
        continue;
      }
      flush();
      blocks.push(groupOf(piece) ?? { kind: 'expr', text: piece });
    }
    flush();
    return blocks;
  }

  if (ops.every(op => op === 'OR')) {
    const items = atoms.map(parseAtom);
    if (items.every(Boolean)) return [{ kind: 'or', items }];
  }
  return [{ kind: 'expr', text }];
}

/** `(a OR b)` / `(a AND b)` with plain comparisons inside: a group block. */
function groupOf(piece) {
  const inner = unwrap(piece);
  if (inner === null) return null;
  const split = splitTopLevel(inner);
  if (!split || split.atoms.length < 2 || new Set(split.ops).size !== 1) return null;
  const items = split.atoms.map(parseAtom);
  if (!items.every(Boolean)) return null;
  return { kind: split.ops[0] === 'OR' ? 'or' : 'and', items };
}

function hasTopLevelOr(text) {
  const split = splitTopLevel(text);
  return !split || split.ops.includes('OR');
}

/** Text of one condition block; `alone` when it is the only block of its rule. */
export function formatBlock(data, alone) {
  if (data.kind === 'cond') return formatAtom(data.atom);
  if (data.kind === 'and') return data.items.map(formatAtom).join(' AND ');
  if (data.kind === 'or') {
    const text = data.items.map(formatAtom).join(' OR ');
    return alone ? text : `(${text})`;
  }
  const text = (data.text ?? '').trim();
  return !alone && hasTopLevelOr(text) ? `(${text})` : text;
}

export function formatCondition(blocks) {
  return blocks.map(block => formatBlock(block, blocks.length === 1)).join(' AND ');
}

// ---------------------------------------------------------------------------------------------
// Rule lines
// ---------------------------------------------------------------------------------------------

/** `condition | action | assignment` (only the first two `|` separate, like the daemon). */
export function parseLine(line) {
  const trimmed = line.trim();
  if (!trimmed || trimmed.startsWith('#')) return null;
  const parts = trimmed.split('|');
  if (parts.length < 3) return null;
  const condition = parts[0].trim();
  const action = parts[1].trim();
  const assign = parts.slice(2).join('|').trim();
  if (!condition || !action) return null;

  const data = { ...createRule(), kind: 'action', action };
  delete data.id;
  delete data.conditions;
  if (action === 'update') {
    const eq = assign.indexOf('=');
    data.conf = eq >= 0 ? assign.slice(0, eq).trim() : assign;
    data.value = eq >= 0 ? assign.slice(eq + 1).trim() : '';
  } else if (!isSimpleAction(action)) {
    data.text = assign;
  }
  return { condition, action: data };
}

export function assignmentOf(action) {
  if (action.action === 'update') return action.conf ? `${action.conf} = ${action.value}` : '';
  return isSimpleAction(action.action) ? '' : (action.text ?? '').trim();
}

export function formatLine(blocks, action) {
  const assign = assignmentOf(action);
  return `${formatCondition(blocks)} | ${action.action} |${assign ? ` ${assign}` : ''}`;
}

export function createAction(action = 'addtags') {
  const data = { ...createRule(), kind: 'action', action };
  delete data.id;
  delete data.conditions;
  if (action === 'delete') data.text = 'instance';
  if (action === 'addtags' || action === 'removetags') data.text = 'TAG';
  return data;
}

// ---------------------------------------------------------------------------------------------
// Graph
// ---------------------------------------------------------------------------------------------

export function edgeId(source, target) {
  return `${source}->${target}`;
}

function node(id, data, x = 0, y = 0) {
  return {
    id,
    type: 'block',
    position: { x, y },
    data,
    deletable: data.kind !== 'start',
  };
}

/** What makes two condition blocks the same block. */
function blockKey(data) {
  return `${data.kind}\u0000${formatBlock(data, false)}`;
}

/**
 * Rules text -> graph (laid out). Lines the daemon ignores are counted in `skipped`.
 * A rule that starts with the same condition blocks as the rule just before it branches off
 * that rule's blocks (only consecutive rules: the order of the rules never changes).
 */
export function rulesToGraph(text, dialect = DAEMON_DIALECT) {
  const nodes = [node(START_ID, { kind: 'start' })];
  const edges = [];
  let skipped = 0;
  let comments = 0;
  let previous = []; // [{ key, id }] condition blocks of the previous rule
  for (const line of String(text ?? '').split('\n')) {
    if (line.trim().startsWith('#')) comments++;
    const rule = dialect.parseLine(line);
    if (!rule) {
      if (line.trim() && !line.trim().startsWith('#')) skipped++;
      continue;
    }
    let parent = START_ID;
    const path = [];
    let shared = true;
    for (const data of conditionToBlocks(rule.condition)) {
      const key = blockKey(data);
      const same = previous[path.length];
      if (shared && same?.key === key) {
        path.push(same);
        parent = same.id;
        continue;
      }
      shared = false;
      const id = nextId();
      nodes.push(node(id, data));
      edges.push({ id: edgeId(parent, id), source: parent, target: id });
      path.push({ key, id });
      parent = id;
    }
    previous = path;
    const id = nextId();
    nodes.push(node(id, rule.action));
    edges.push({ id: edgeId(parent, id), source: parent, target: id });
  }
  return { ...layout(nodes, edges, true), skipped, comments };
}

function childrenMap(edges) {
  const map = new Map();
  for (const edge of edges) {
    if (!map.has(edge.source)) map.set(edge.source, []);
    map.get(edge.source).push(edge.target);
  }
  return map;
}

/** Children of each block in rule order (top to bottom, then left to right). */
function orderedChildren(nodes, edges) {
  const byId = new Map(nodes.map(n => [n.id, n]));
  const map = childrenMap(edges);
  for (const [id, list] of map) {
    const kept = list.filter(child => byId.has(child));
    kept.sort((a, b) => {
      const pa = byId.get(a).position;
      const pb = byId.get(b).position;
      return pa.y - pb.y || pa.x - pb.x;
    });
    map.set(id, kept);
  }
  return map;
}

/**
 * Tidy tree layout: one lane per action, each block level with its first child (so the rules
 * read like a list, from the top). With `keepOrder`
 * the children keep the order of `edges` (used right after parsing); otherwise the current
 * vertical order is kept, so the rule order never changes.
 */
export function layout(nodes, edges, keepOrder = false) {
  const children = keepOrder ? childrenMap(edges) : orderedChildren(nodes, edges);
  const positions = new Map();
  let lane = 0;
  const seen = new Set();
  function place(id, depth) {
    seen.add(id);
    const kids = (children.get(id) ?? []).filter(kid => !seen.has(kid));
    const offsets = kids.map(kid => place(kid, depth + 1));
    const center = offsets.length ? offsets[0] : lane++;
    positions.set(id, { x: depth * COLUMN, y: center * LANE });
    return center;
  }
  place(START_ID, 0);
  // Blocks not linked to the tree: one row below it
  let x = 0;
  for (const n of nodes) {
    if (positions.has(n.id)) continue;
    positions.set(n.id, { x, y: (lane + 0.5) * LANE });
    x += COLUMN;
  }
  return {
    nodes: nodes.map(n => ({ ...n, position: positions.get(n.id) })),
    edges,
  };
}

/** Blocks of the first `count` rules (with the start): what the view first shows. */
export function firstRules(nodes, count = 6) {
  return nodes.filter(n => n.position.y < count * LANE).map(n => ({ id: n.id }));
}

/** Problem of a daemon action block (`''` when it is fine). */
function daemonActionIssue(data) {
  if (data.action === 'update') {
    return data.conf?.trim() && String(data.value ?? '').trim() ? '' : 'wf_err_param';
  }
  if (data.action === 'delete') {
    return /instance|watchfile|archive/.test(data.text ?? '') ? '' : 'wf_err_delete';
  }
  if (!isSimpleAction(data.action) && !(data.text ?? '').trim()) return 'wf_err_param';
  if (data.text?.includes('\n')) return 'wf_err_param';
  return '';
}

/** The rules of the daemon: `condition | action | assignment`. */
export const DAEMON_DIALECT = {
  parseLine,
  formatLine,
  actionIssue: daemonActionIssue,
};

function blockIssue(data, dialect) {
  if (data.kind === 'cond') return atomIssue(data.atom);
  if (data.kind === 'and' || data.kind === 'or') {
    if (!data.items?.length) return 'wf_err_empty_group';
    return data.items.map(atomIssue).find(Boolean) ?? '';
  }
  if (data.kind === 'expr') {
    const text = (data.text ?? '').trim();
    if (!text) return 'wf_err_value';
    return splitTopLevel(text) ? '' : 'wf_err_expr';
  }
  if (data.kind === 'action') return dialect.actionIssue(data);
  return '';
}

function atomIssue(atom) {
  if (!atom?.field?.trim() || !String(atom.val ?? '').trim()) return 'wf_err_value';
  if (atom.raw === undefined && /[|\n]/.test(`${atom.field}${atom.val}`)) return 'wf_err_value';
  return '';
}

/**
 * Graph -> rules. Returns the text, the rule number of each action block (`order`, from 1),
 * and the problems found ({ id, key }): a rule is written only when its whole path is valid.
 */
export function graphToRules(nodes, edges, dialect = DAEMON_DIALECT) {
  const byId = new Map(nodes.map(n => [n.id, n]));
  const children = orderedChildren(nodes, edges);
  const lines = [];
  const order = {};
  const issues = [];
  const visited = new Set();

  function visit(id, path, pathOk) {
    if (visited.has(id)) return;
    visited.add(id);
    const current = byId.get(id);
    const data = current.data;
    const issue = blockIssue(data, dialect);
    if (issue) issues.push({ id, key: issue });
    const ok = pathOk && !issue;
    const kids = children.get(id) ?? [];

    if (data.kind === 'action') {
      if (!path.length) {
        issues.push({ id, key: 'wf_err_no_condition' });
      } else if (ok) {
        lines.push(dialect.formatLine(path, data));
        order[id] = lines.length;
      }
      return;
    }
    if (data.kind !== 'start' && !kids.length) issues.push({ id, key: 'wf_err_dead_end' });
    const next = data.kind === 'start' ? path : [...path, data];
    for (const kid of kids) visit(kid, next, ok);
  }

  if (byId.has(START_ID)) visit(START_ID, [], true);
  for (const n of nodes) {
    if (!visited.has(n.id)) issues.push({ id: n.id, key: 'wf_err_orphan' });
  }
  return { text: lines.join('\n'), order, issues };
}

/** Can `source` be linked to `target`? (a tree: one parent per block, no loops) */
export function canConnect(nodes, edges, source, target) {
  if (!source || !target || source === target || target === START_ID) return false;
  const byId = new Map(nodes.map(n => [n.id, n]));
  if (byId.get(source)?.data.kind === 'action' || !byId.has(target)) return false;
  const parents = new Map();
  for (const edge of edges) {
    if (edge.target !== target) parents.set(edge.target, edge.source);
  }
  for (let id = source; id; id = parents.get(id)) {
    if (id === target) return false;
  }
  return true;
}

/** Links `source` to `target`, replacing the link that reached `target` before. */
export function connect(edges, source, target) {
  return [
    ...edges.filter(edge => edge.target !== target),
    { id: edgeId(source, target), source, target },
  ];
}

/** Puts `id` on the link `link` (the link now goes through it). */
export function insertOnLink(edges, link, id) {
  return [
    ...edges.filter(edge => edge.id !== link.id && edge.target !== id),
    { id: edgeId(link.source, id), source: link.source, target: id },
    { id: edgeId(id, link.target), source: id, target: link.target },
  ];
}

/** What the rules can do that cannot be undone. */
export function impact(nodes) {
  const deletes = nodes.filter(n => n.data.kind === 'action' && n.data.action === 'delete');
  return {
    instance: deletes.some(n => /instance/.test(n.data.text ?? '')),
    file: deletes.some(n => /watchfile/.test(n.data.text ?? '')),
  };
}
