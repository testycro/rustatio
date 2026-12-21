// Dialect of the workflow view for the watcher rules (see workflow.js).
// Line: `condition | action | tags | strikes=3 window=1h duration=1h announce=130 …`
// No imports from Svelte: testable with `node --test`.
import { createAtom, formatAtom } from './workflow.js';
import {
  WATCH_ACTIONS,
  WATCH_DEFAULTS,
  parseWatchOptions,
  serializeWatchTail,
} from './watchRules.js';

export const WATCH_ATOM_OPERATORS = ['~', '=', '!=', '>', '>=', '<', '<='];

/** Same units as the daemon (`3600`, `90s`, `30min`, `30m`, `2h`, `1h30`, `1d`); `null` if invalid. */
export function parseDuration(text) {
  const value = String(text ?? '')
    .trim()
    .toLowerCase();
  if (!value) return null;
  const number = s => (/^\d+(\.\d+)?$/.test(s.trim()) ? Number(s) : null);
  const plain = number(value);
  if (plain !== null) return plain;
  const hm = /^(\d+(?:\.\d+)?)h(\d+(?:\.\d+)?)(?:min|m)?$/.exec(value);
  if (hm) return Number(hm[1]) * 3600 + Number(hm[2]) * 60;
  for (const [unit, factor] of [
    ['min', 60],
    ['s', 1],
    ['m', 60],
    ['h', 3600],
    ['d', 86400],
  ]) {
    if (value.endsWith(unit)) {
      const n = number(value.slice(0, -unit.length));
      if (n !== null) return n * factor;
    }
  }
  return null;
}

export function createWatchAction(action = 'pause') {
  return { kind: 'action', action, tags: '', ...WATCH_DEFAULTS };
}

export function createWatchAtom() {
  return createAtom('log.message', '~', 'error');
}

/** `condition | action | tags | options`: at least the three first parts, like the daemon. */
export function parseWatchLine(line) {
  const trimmed = line.trim();
  if (!trimmed || trimmed.startsWith('#')) return null;
  const parts = trimmed.split('|');
  if (parts.length < 3) return null;
  const condition = parts[0].trim();
  const action = parts[1].trim().toLowerCase();
  if (!condition || !action) return null;
  const data = {
    kind: 'action',
    action,
    tags: parts[2].trim(),
    ...parseWatchOptions(parts.slice(3).join('|')),
  };
  return { condition, action: data };
}

/** A value with spaces must be quoted for the rules language (`log.message ~ "no route"`). */
function quoted(block) {
  const fix = atom => {
    if (atom.raw !== undefined) return atom;
    const val = String(atom.val ?? '').trim();
    const open = /^(".*"|'.*')$/.test(val);
    return open || !/[\s()]/.test(val) ? atom : { ...atom, val: `"${val.replaceAll('"', '')}"` };
  };
  if (block.kind === 'cond') return { ...block, atom: fix(block.atom) };
  if (block.kind === 'and' || block.kind === 'or') {
    return { ...block, items: block.items.map(fix) };
  }
  return block;
}

export function formatWatchLine(blocks, action) {
  const condition = blocks
    .map(block => quoted(block))
    .map((block, _, all) => {
      if (block.kind === 'cond') return formatAtom(block.atom);
      if (block.kind === 'and') return block.items.map(formatAtom).join(' AND ');
      if (block.kind === 'or') {
        const text = block.items.map(formatAtom).join(' OR ');
        return all.length === 1 ? text : `(${text})`;
      }
      const text = (block.text ?? '').trim();
      return all.length === 1 ? text : `(${text})`;
    })
    .join(' AND ');
  const tags = String(action.tags ?? '').trim();
  return `${condition} | ${action.action} |${tags ? ` ${tags}` : ''} | ${serializeWatchTail(action)}`;
}

/** Problem of an action block (`''` when fine): same checks as the daemon. */
export function watchActionIssue(data) {
  if (!WATCH_ACTIONS.includes(data.action)) return 'wf_err_watch_action';
  if (data.action === 'addtags' && !String(data.tags ?? '').trim()) return 'wf_err_param';
  if (/[|\n]/.test(String(data.tags ?? ''))) return 'wf_err_param';
  const strikes = String(data.strikes ?? '').trim();
  if (strikes !== '' && !(/^\d+$/.test(strikes) && Number(strikes) > 0)) return 'wf_err_strikes';
  for (const key of ['window', 'announce']) {
    const value = String(data[key] ?? '').trim();
    if (value === '') continue;
    const seconds = parseDuration(value);
    if (seconds === null || seconds <= 0) return 'wf_err_duration';
  }
  const duration = String(data.duration ?? '').trim();
  if (duration !== '' && parseDuration(duration) === null) return 'wf_err_duration';
  for (const key of ['announce_on', 'reset_on']) {
    if (/["|\n]/.test(String(data[key] ?? ''))) return 'wf_err_words';
  }
  return '';
}

/** Short text under the action name of a block: tags, then strikes / window → duration. */
export function watchSummary(data) {
  const tags = String(data.tags ?? '').trim();
  const strikes = String(data.strikes || WATCH_DEFAULTS.strikes);
  const window = String(data.window || WATCH_DEFAULTS.window);
  const duration = String(data.duration || WATCH_DEFAULTS.duration);
  const length = parseDuration(duration) === 0 ? '∞' : duration;
  return `${tags ? `${tags} · ` : ''}×${strikes} / ${window} → ${length}`;
}

export const WATCH_DIALECT = {
  parseLine: parseWatchLine,
  formatLine: formatWatchLine,
  actionIssue: watchActionIssue,
};
