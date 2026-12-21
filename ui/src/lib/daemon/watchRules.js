// Pure helpers for the watcher rules editor (no imports: testable with `node --test`).
// Rule line format: `condition | action | tags | strikes=N window=… duration=… announce=…`
// Every rule carries its own settings: they are always written, so the file says it all.

export const WATCH_ACTIONS = ['pause', 'stop', 'addtags'];

// Fields a watcher condition can read (the line of log, then the torrent it is about).
export const WATCH_FIELDS = [
  'log.message',
  'log.error',
  'log.level',
  'log.torrent',
  'log.announcing',
  'tags',
  'stats.state',
  'torrent.announce',
  'torrent.name',
];

export const WATCH_OPERATORS = ['~', '=', '!='];
export const WATCH_LEVELS = ['ERROR', 'WARN', 'INFO', 'DEBUG', 'TRACE'];

// Built-in values of an option left out of a rule (same as the daemon).
export const WATCH_DEFAULTS = {
  strikes: '3',
  window: '1h',
  duration: '1h',
  announce: '130',
  announce_on: 'announcing',
  reset_on: 'complete/successfully',
};
const OPTION_KEYS = Object.keys(WATCH_DEFAULTS);
// Lists of words: empty means "turned off", not "built-in value"
const WORD_KEYS = ['announce_on', 'reset_on'];

/** Splits options on spaces, commas and semicolons, except inside quotes. */
function splitOptions(text) {
  return String(text ?? '').match(/(?:[^\s,;"]+|"[^"]*")+/g) ?? [];
}

/** `complete/successfully` (as typed) → value of the option, quoted where needed. */
function wordsOption(value) {
  const words = String(value ?? '')
    .split('/')
    .map(word => word.trim().replace(/^"|"$/g, '').trim())
    .filter(Boolean);
  if (!words.length) return '""';
  return words.map(word => (/[\s,;]/.test(word) ? `"${word}"` : word)).join('/');
}

/** Value of an option in the editor: words without their quotes. */
function wordsField(value) {
  return value
    .split('/')
    .map(word => word.trim().replace(/^"|"$/g, ''))
    .filter(Boolean)
    .join('/');
}

let nextId = 1;
const newId = () => `w${nextId++}`;

export function createWatchCondition(logOp = 'AND') {
  return { id: newId(), logOp, field: 'log.message', op: '~', val: '' };
}

export function createWatchRule() {
  return {
    id: newId(),
    conditions: [
      { id: newId(), logOp: 'AND', field: 'log.level', op: '~', val: 'WARN' },
      createWatchCondition(),
    ],
    action: 'pause',
    tags: '',
    ...WATCH_DEFAULTS,
    raw: null,
  };
}

function quoteValue(field, value) {
  const text = String(value ?? '').trim();
  if (text === '') return '""';
  if (/^".*"$|^'.*'$/.test(text)) return text;
  if (field === 'log.announcing' && /^(true|false)$/i.test(text)) return text.toLowerCase();
  if (/^[A-Za-z0-9_@./:-]+$/.test(text) && !/^(true|false|null)$/i.test(text)) return text;
  return `"${text.replaceAll('"', '')}"`;
}

function unquote(text) {
  const trimmed = text.trim();
  if (/^".*"$|^'.*'$/.test(trimmed)) return trimmed.slice(1, -1);
  return trimmed;
}

/** `a ~ "x" AND b = y` → conditions, or null when the editor cannot show it (OR, NOT, ()). */
export function parseWatchCondition(text) {
  if (/[()]|\bOR\b|\bNOT\b/i.test(text)) return null;
  const parts = text.split(/\s+AND\s+/i);
  const conditions = [];
  for (const part of parts) {
    const match = part.trim().match(/^([A-Za-z_][\w.]*)\s*(!=|~|=|:)\s*(.+)$/);
    if (!match) return null;
    const [, field, op, value] = match;
    conditions.push({
      id: newId(),
      logOp: 'AND',
      field,
      op: op === ':' ? '=' : op,
      val: unquote(value),
    });
  }
  return conditions.length ? conditions : null;
}

export function parseWatchOptions(text) {
  const options = { ...WATCH_DEFAULTS };
  for (const item of splitOptions(text)) {
    const at = item.indexOf('=');
    if (at < 0) continue;
    const key = item.slice(0, at).trim().toLowerCase();
    const value = item.slice(at + 1).trim();
    if (!(key in options)) continue;
    options[key] = WORD_KEYS.includes(key) ? wordsField(value) : value;
  }
  return options;
}

/** Rules file → rules of the editor. Comments are dropped; unreadable lines are kept as raw. */
export function parseWatchRules(text) {
  const rules = [];
  for (const line of String(text ?? '').split('\n')) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const parts = trimmed.split('|');
    const [condition = '', action = '', tags = '', ...rest] = parts.map(p => p.trim());
    const conditions = parseWatchCondition(condition);
    const options = parseWatchOptions(rest.join('|'));
    rules.push({
      id: newId(),
      conditions: conditions ?? [],
      action: action.toLowerCase(),
      tags,
      ...options,
      // A condition the list cannot edit is kept as it is
      raw: conditions ? null : condition,
    });
  }
  return rules;
}

export function serializeWatchCondition(rule) {
  if (rule.raw) return rule.raw;
  return rule.conditions
    .filter(c => c.field)
    .map((c, i) => {
      const term = `${c.field} ${c.op} ${quoteValue(c.field, c.val)}`;
      return i === 0 ? term : `AND ${term}`;
    })
    .join(' ');
}

/** `strikes=3 window=1h …`: every option of a rule, always written. */
export function serializeWatchTail(rule) {
  return OPTION_KEYS.map(key => {
    const value = String(rule[key] ?? '').trim();
    if (WORD_KEYS.includes(key)) return `${key}=${wordsOption(value)}`;
    return `${key}=${value === '' ? WATCH_DEFAULTS[key] : value}`;
  }).join(' ');
}

export function serializeWatchRule(rule) {
  const options = serializeWatchTail(rule);
  const tags = String(rule.tags ?? '').trim();
  const line = `${serializeWatchCondition(rule)} | ${rule.action} | ${tags}`;
  return options ? `${line} | ${options}` : line.trimEnd();
}

export function serializeWatchRules(rules) {
  return rules.map(serializeWatchRule).join('\n') + (rules.length ? '\n' : '');
}
