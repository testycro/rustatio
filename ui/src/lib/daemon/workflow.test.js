import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  START_ID,
  canConnect,
  conditionToBlocks,
  connect,
  createAction,
  createAtom,
  formatCondition,
  graphToRules,
  impact,
  insertOnLink,
  layout,
  parseAtom,
  rulesToGraph,
  splitTopLevel,
} from './workflow.js';

const DEFAULT_RULES = readFileSync(
  new URL('../../../../rustatio-daemon/src/default_rules.txt', import.meta.url),
  'utf8'
);

const lines = text =>
  text
    .split('\n')
    .map(line => line.trim())
    .filter(line => line && !line.startsWith('#'));

const roundTrip = text => {
  const { nodes, edges } = rulesToGraph(text);
  return graphToRules(nodes, edges);
};

test('the default rules survive a round trip unchanged, in the same order', () => {
  const { text, issues } = roundTrip(DEFAULT_RULES);
  assert.deepEqual(issues, []);
  assert.deepEqual(lines(text), lines(DEFAULT_RULES));
});

test('AND, OR, quotes and parentheses are split at the top level only', () => {
  assert.deepEqual(splitTopLevel('a = 1 AND (b = 2 or c = 3) OR torrent.name ~ "x AND y"'), {
    atoms: ['a = 1', '(b = 2 or c = 3)', 'torrent.name ~ "x AND y"'],
    ops: ['AND', 'OR'],
  });
  assert.deepEqual(splitTopLevel('tags = ORANGE'), { atoms: ['tags = ORANGE'], ops: [] });
  assert.equal(splitTopLevel('(a = 1'), null);
  assert.equal(splitTopLevel('a = "open'), null);
});

test('comparisons keep their exact text', () => {
  assert.deepEqual(parseAtom('stats.ratio:1.8 - 2.4'), {
    field: 'stats.ratio',
    op: ':',
    val: '1.8 - 2.4',
    raw: 'stats.ratio:1.8 - 2.4',
  });
  assert.equal(parseAtom('NOT tags = P'), null);
  assert.equal(parseAtom('(tags = P)'), null);
  assert.equal(parseAtom('torrent.info_hash abcd'), null);
  assert.equal(parseAtom('torrent.name = "a (b)"').val, '"a (b)"');
});

test('conditions become blocks: one comparison, AND groups, OR groups, free text', () => {
  const kinds = text => conditionToBlocks(text).map(block => block.kind);
  assert.deepEqual(kinds('tags = P'), ['cond']);
  assert.deepEqual(kinds('tags = P AND stats.ratio > 2'), ['and']);
  assert.deepEqual(kinds('tags = P OR tags = I'), ['or']);
  assert.deepEqual(kinds('tags = P AND (tags = I OR tags = F) AND stats.ratio > 1'), [
    'cond',
    'or',
    'cond',
  ]);
  assert.deepEqual(kinds('tags = P OR tags = I AND stats.ratio > 1'), ['expr']);
  assert.deepEqual(kinds('NOT tags = P AND stats.ratio > 1'), ['expr', 'cond']);
  assert.deepEqual(kinds('(a = 1 AND (b = 2 OR c = 3))'), ['expr']);
});

test('every kind of condition is written back with the same meaning', () => {
  for (const condition of [
    'tags = P OR tags = I',
    'tags = P AND (tags = I OR tags = F) AND stats.ratio > 1',
    'tags = P OR tags = I AND stats.ratio > 1',
    'NOT tags = P AND stats.ratio > 1',
    'torrent.info_hash abcd AND tags != x',
    'stats.ratio:2-2 AND torrent.name ~ "a AND b"',
  ]) {
    assert.equal(formatCondition(conditionToBlocks(condition)), condition);
  }
  // Lower-case joins come back upper-case (same meaning for the daemon)
  assert.equal(formatCondition(conditionToBlocks('a = 1 and b = 2')), 'a = 1 AND b = 2');
});

test('free text with an OR is put in parentheses when it is chained', () => {
  const blocks = [
    { kind: 'expr', text: 'a = 1 OR b = 2 AND c = 3' },
    { kind: 'cond', atom: createAtom('tags', '!=', 'x') },
  ];
  assert.equal(formatCondition(blocks), '(a = 1 OR b = 2 AND c = 3) AND tags != x');
});

test('lines the daemon ignores and comments are counted', () => {
  const graph = rulesToGraph('# note\ntags = P | stop\n\ntags = P | stop |');
  assert.equal(graph.comments, 1);
  assert.equal(graph.skipped, 1);
  assert.equal(graphToRules(graph.nodes, graph.edges).text, 'tags = P | stop |');
});

test('the assignment keeps everything after the second |', () => {
  const { text } = roundTrip('tags = P | addtags | a|b');
  assert.equal(text, 'tags = P | addtags | a|b');
});

test('the vertical position decides the rule order', () => {
  const { nodes, edges } = rulesToGraph('tags = A | stop |\ntags = B | stop |');
  const second = nodes.find(n => n.data.atom?.val === 'B');
  const moved = nodes.map(n => (n.id === second.id ? { ...n, position: { x: 0, y: -500 } } : n));
  assert.deepEqual(lines(graphToRules(moved, edges).text), [
    'tags = B | stop |',
    'tags = A | stop |',
  ]);
});

test('a branch shares its first conditions between rules', () => {
  const nodes = [
    { id: START_ID, position: { x: 0, y: 0 }, data: { kind: 'start' } },
    {
      id: 'c',
      position: { x: 1, y: 0 },
      data: { kind: 'cond', atom: createAtom('tags', '=', 'P') },
    },
    {
      id: 'd',
      position: { x: 2, y: 0 },
      data: { kind: 'cond', atom: createAtom('stats.ratio', '>', '1') },
    },
    { id: 'a1', position: { x: 3, y: 0 }, data: createAction('stop') },
    { id: 'a2', position: { x: 2, y: 100 }, data: createAction('pause') },
  ];
  let edges = connect([], START_ID, 'c');
  edges = connect(edges, 'c', 'd');
  edges = connect(edges, 'd', 'a1');
  edges = connect(edges, 'c', 'a2');
  const result = graphToRules(nodes, edges);
  assert.deepEqual(lines(result.text), [
    'tags = P AND stats.ratio > 1 | stop |',
    'tags = P | pause |',
  ]);
  assert.deepEqual(result.order, { a1: 1, a2: 2 });
});

test('consecutive rules with the same first conditions share them, the order is kept', () => {
  const text = [
    'tags = end AND stats.state != "Stopped" | stop |',
    'tags = end AND stats.state != "Stopped" | addtags | done',
    'tags = end AND stats.ratio > 2 | pause |',
    'tags = x | stop |',
    'tags = end | resume |',
  ].join('\n');
  const { nodes, edges } = rulesToGraph(text);
  // One block for the first two rules, one more for the third (its group differs), then 1 + 1
  assert.equal(nodes.filter(n => n.data.kind !== 'action' && n.data.kind !== 'start').length, 4);
  assert.deepEqual(lines(graphToRules(nodes, edges).text), lines(text));
  assert.deepEqual(lines(roundTrip(DEFAULT_RULES).text), lines(DEFAULT_RULES));
});

test('unfinished paths, orphans and empty values are reported and not written', () => {
  const nodes = [
    { id: START_ID, position: { x: 0, y: 0 }, data: { kind: 'start' } },
    {
      id: 'c',
      position: { x: 1, y: 0 },
      data: { kind: 'cond', atom: createAtom('tags', '=', '') },
    },
    { id: 'a', position: { x: 2, y: 0 }, data: createAction('stop') },
    { id: 'dead', position: { x: 1, y: 100 }, data: { kind: 'cond', atom: createAtom() } },
    { id: 'lost', position: { x: 5, y: 5 }, data: createAction('stop') },
    { id: 'bare', position: { x: 1, y: 200 }, data: createAction('start') },
  ];
  let edges = connect([], START_ID, 'c');
  edges = connect(edges, 'c', 'a');
  edges = connect(edges, START_ID, 'dead');
  edges = connect(edges, START_ID, 'bare');
  const result = graphToRules(nodes, edges);
  assert.equal(result.text, '');
  assert.deepEqual(result.issues.map(issue => `${issue.id}:${issue.key}`).sort(), [
    'bare:wf_err_no_condition',
    'c:wf_err_value',
    'dead:wf_err_dead_end',
    'lost:wf_err_orphan',
  ]);
});

test('actions check their parameters', () => {
  const check = data => {
    const nodes = [
      { id: START_ID, position: { x: 0, y: 0 }, data: { kind: 'start' } },
      { id: 'c', position: { x: 1, y: 0 }, data: { kind: 'cond', atom: createAtom() } },
      { id: 'a', position: { x: 2, y: 0 }, data },
    ];
    const edges = connect(connect([], START_ID, 'c'), 'c', 'a');
    return graphToRules(nodes, edges).issues.map(issue => issue.key);
  };
  assert.deepEqual(check(createAction('delete')), []);
  assert.deepEqual(check({ ...createAction('delete'), text: 'oops' }), ['wf_err_delete']);
  assert.deepEqual(check({ ...createAction('addtags'), text: ' ' }), ['wf_err_param']);
  assert.deepEqual(check({ ...createAction('update'), conf: 'config.upload_rate', value: '' }), [
    'wf_err_param',
  ]);
  assert.deepEqual(check(createAction('resume')), []);
});

test('links keep a tree: one parent, no loop, nothing into the start, nothing out of an action', () => {
  const { nodes, edges } = rulesToGraph('tags = P AND (tags = A OR tags = B) | stop |');
  const [, first, second, action] = nodes.map(n => n.id);
  assert.equal(canConnect(nodes, edges, second, first), false);
  assert.equal(canConnect(nodes, edges, first, START_ID), false);
  assert.equal(canConnect(nodes, edges, action, first), false);
  assert.equal(canConnect(nodes, edges, START_ID, action), true);
  const rewired = connect(edges, START_ID, action);
  assert.equal(rewired.filter(edge => edge.target === action).length, 1);
});

test('a block dropped on a link is inserted into it', () => {
  const { nodes, edges } = rulesToGraph('tags = P | stop |');
  const link = edges.at(-1);
  const inserted = insertOnLink(edges, link, 'new');
  const all = [
    ...nodes,
    {
      id: 'new',
      position: { x: 0, y: 0 },
      data: { kind: 'cond', atom: createAtom('tags', '!=', 'x') },
    },
  ];
  assert.equal(graphToRules(all, inserted).text, 'tags = P AND tags != x | stop |');
});

test('the layout puts the rules in lanes, in order, without moving the start', () => {
  const graph = rulesToGraph('tags = A | stop |\ntags = B | stop |\ntags = C | stop |');
  const tidy = layout(graph.nodes, graph.edges);
  const actions = tidy.nodes.filter(n => n.data.kind === 'action').map(n => n.position.y);
  assert.deepEqual(
    actions,
    [...actions].sort((a, b) => a - b)
  );
  assert.equal(new Set(actions).size, 3);
  assert.equal(
    graphToRules(tidy.nodes, tidy.edges).text,
    graphToRules(graph.nodes, graph.edges).text
  );
});

test('deletions are flagged', () => {
  const { nodes } = rulesToGraph('tags = P | delete | watchfile,archive\ntags = Q | stop |');
  assert.deepEqual(impact(nodes), { instance: false, file: true });
});
