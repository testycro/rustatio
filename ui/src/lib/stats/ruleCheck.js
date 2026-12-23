import { t } from '../i18n/index.js';

// Texts of the problems found by the daemon in its rules (rustatio-daemon/src/rule_check.rs).

const numbers = rules => rules.join(', ');

const TEXTS = {
  conflict: ({ rules, values }) => [
    t('Rules {rules} contradict each other on {targets}.', {
      rules: numbers(rules),
      targets: (values.targets ?? []).join(', '),
    }),
    values.by_hand
      ? t(
          'The rules never get there by themselves: only a tag added or removed by hand leads to it. They then act again at every cycle.'
        )
      : t(
          'On such a torrent, each one undoes the other at every cycle: the last one wins and the first one has no effect.'
        ),
  ],
  repeat: ({ rules }) => [
    t('Rule {rules} acts again at every cycle.', { rules: numbers(rules) }),
    t(
      'Its condition is still true once it has acted. Exclude the value it sets, for example: AND config.upload_rate != 0.'
    ),
  ],
  repeat_tags: ({ rules }) => [
    t('Rule {rules} still applies once its tags are up to date.', { rules: numbers(rules) }),
    t('Harmless, but it fills the journal at every cycle. Add the tag to its condition.'),
  ],
  overwrite: ({ rules }) => [
    t('Rule {second} replaces the value set by rule {first} in the same cycle.', {
      first: rules[0],
      second: rules[1],
    }),
    t('The last rule wins. Check that their order is the one you want.'),
  ],
  never_true: ({ rules }) => [
    t('Rule {rules} can never apply: its condition is impossible.', { rules: numbers(rules) }),
    t(
      'Two parts of the condition exclude each other, or a value does not exist (states start with a capital letter: Running, Stopped, Paused).'
    ),
  ],
  wrong_state: ({ rules, values }) => [
    t('Rule {rules} can never apply: "{action}" is not possible in the state it asks for.', {
      rules: numbers(rules),
      action: values.action,
    }),
    t(
      'start needs a stopped torrent, stop and pause a running one, resume a paused one. Any other torrent is skipped.'
    ),
  ],
  always_true: ({ rules, values }) => [
    t('Rule {rules} applies "{action}" to every torrent.', {
      rules: numbers(rules),
      action: values.action,
    }),
    t('Its condition is always true. Add a condition that limits it.'),
  ],
  never_reached: ({ rules }) => [
    t('Rule {rules} never gets to act.', { rules: numbers(rules) }),
    t('The rules above it always change the torrent first, or it needs a tag that never stays.'),
  ],
  duplicate: ({ rules }) => [
    t('Rules {rules} are identical.', { rules: numbers(rules) }),
    t('One of them can be removed.'),
  ],
  deletion: ({ rules, values }) => [
    values.cycles > 1
      ? t('Rule {rules} deletes torrents: here is the shortest way there, in {cycles} cycles.', {
          rules: numbers(rules),
          cycles: values.cycles,
        })
      : t('Rule {rules} deletes torrents: here is the shortest way there, in a single cycle.', {
          rules: numbers(rules),
        }),
    t('Not a mistake: check that this is what you want, a deleted torrent cannot be brought back.'),
  ],
  delete_without_instance: ({ rules }) => [
    t('Rule {rules} does not delete the torrent itself.', { rules: numbers(rules) }),
    t(
      'Only its file in the watch folder is deleted or archived: a torrent added another way stays, and the rule starts again at every cycle. Add "instance" to delete it too.'
    ),
  ],
  watcher_undone: ({ rules, values }) => [
    t('Rule {rules} undoes the watcher rule {watcher} at the next cycle.', {
      rules: numbers(rules),
      watcher: values.watcher,
    }),
    t(
      'The watcher pauses or stops the torrent, then this rule starts it again. Exclude the tag put by the watcher: AND tags != ...'
    ),
  ],
  syntax: ({ values }) => [
    t('A line cannot be read and is ignored.'),
    values.error || t('Expected: condition, action and value, separated by vertical bars'),
  ],
  watcher_syntax: ({ values }) => [
    t('A watcher rule cannot be read and is ignored.'),
    values.error || t('Expected: condition, action and value, separated by vertical bars'),
  ],
  unknown_action: ({ rules, values }) => [
    t('Rule {rules} is ignored: unknown action "{action}".', {
      rules: numbers(rules),
      action: values.action,
    }),
    t('Possible actions: start, stop, pause, resume, delete, update, addtags, removetags.'),
  ],
  unknown_field: ({ rules, values }) => [
    t('Rule {rules} is ignored: the field "{field}" does not exist.', {
      rules: numbers(rules),
      field: values.field,
    }),
    t('Check its name in the help of the rules editor.'),
  ],
  missing_default: ({ rules, values }) => [
    t('Rule {rules} is ignored: "default_config.{key}" is not set.', {
      rules: numbers(rules),
      key: values.key,
    }),
    t('Save the default settings of the app, or write a value in the rule.'),
  ],
  no_tags: ({ rules }) => [
    t('Rule {rules} does nothing: no tag is given.', { rules: numbers(rules) }),
    t('Write the tags after the action, separated by commas.'),
  ],
  no_target: ({ rules }) => [
    t('Rule {rules} deletes nothing.', { rules: numbers(rules) }),
    t('Say what to delete: instance, watchfile, archive.'),
  ],
  bad_assignment: ({ rules, values }) => [
    t('Rule {rules} changes nothing: "{assign}" cannot be read.', {
      rules: numbers(rules),
      assign: values.assign,
    }),
    t('Expected: config.setting = value'),
  ],
  unknown_setting: ({ rules, values }) => [
    t('Rule {rules} changes nothing: the setting "config.{setting}" does not exist.', {
      rules: numbers(rules),
      setting: values.setting,
    }),
    t('The app ignores it without an error, and the rule starts again at every cycle.'),
  ],
  bad_value: ({ rules, values }) => [
    t('Rule {rules} always fails: "{assign}" is refused by the app.', {
      rules: numbers(rules),
      assign: values.assign,
    }),
    t('The value has the wrong type or is out of range.'),
  ],
  odd_value: ({ rules, values }) => [
    t('Rule {rules} sets an unusual value: "{assign}".', {
      rules: numbers(rules),
      assign: values.assign,
    }),
    t('A negative rate or a percentage above 100 makes no sense.'),
  ],
};

/** What to show for a problem: { title, help }. An unknown one (newer daemon) shows its code. */
export function describeFinding(finding) {
  const [title, help] = TEXTS[finding.code]?.(finding) ?? [finding.code, ''];
  return { title, help };
}

/** The torrent of the example, in the language of the rules: `["stats.ratio = 2.5", "tags = F"]`. */
export function describeExample(example) {
  return example.map(([path, value]) => {
    if (path === 'tags') {
      return value.length > 0 ? `tags = ${value.join(', ')}` : t('no tag');
    }
    // The rule already holds the hash: only whether it matches is known
    if (path.startsWith('torrent.info_hash')) return value ? path : path.replace(' = ', ' != ');
    return `${path} = ${value === null ? 'null' : value}`;
  });
}

/** How a torrent gets into a conflict: `[{ seen, rules, tags }]`, one entry per cycle. */
export function describePath(finding) {
  return (finding.path ?? []).map(({ example, steps, tags }) => ({
    seen: describeExample(example),
    rules: steps.join(', '),
    tags: tags.length > 0 ? tags.join(', ') : t('no tag'),
  }));
}

const PREVIEW = {
  delete: count => t('delete {count} torrent(s)', { count }),
  stop: count => t('stop {count} torrent(s)', { count }),
  pause: count => t('pause {count} torrent(s)', { count }),
  start: count => t('start {count} torrent(s)', { count }),
  resume: count => t('resume {count} torrent(s)', { count }),
  update: count => t('change the settings of {count} torrent(s)', { count }),
  tags: count => t('change the tags of {count} torrent(s)', { count }),
};

/** `[{ action, text, names, count }]`, the most serious first. */
export function describePreview(preview) {
  return Object.keys(PREVIEW)
    .filter(action => preview?.[action]?.count > 0)
    .map(action => ({
      action,
      text: PREVIEW[action](preview[action].count),
      names: preview[action].names,
      count: preview[action].count,
    }));
}

/** The random ranges of the rules: `[{ range, rules, value }]`, `value` empty until it is drawn. */
export function describeThresholds(thresholds) {
  return (thresholds ?? []).map(({ path, low, high, value, rules }) => ({
    range: `${path}: ${low} - ${high}`,
    rules: rules.join(', '),
    // Rounded up, so that a ratio shown as equal is not taken for one that is above
    value: value === null ? '' : (Math.ceil(value * 100) / 100).toFixed(2),
  }));
}
