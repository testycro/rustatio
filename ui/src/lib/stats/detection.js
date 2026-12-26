import { t } from '../i18n/index.js';
import { checkBandwidth, findConsistencyIssues, mergeProposals, peakRate } from './consistency.js';
import { DETECTION_TIPS, IMPORTANCE_ORDER } from './detectionTips.js';

// Checks every torrent against the detection charter (see detectionTips.js). Each check gives
// its findings `{ instance, message, patch }`; a finding without patch has nothing to fix
// automatically. A patch uses the keys of the instance form, like the other fixes.

export const DEFAULT_MAX_STOP_RATIO = 2;
const DEFAULT_RANDOM_RANGE = 20;
// Below this random range a "randomized" rate is practically static.
const MIN_EFFECTIVE_RANDOM_PERCENT = 5;

const PATCH_LABELS = {
  selectedClient: t('client'),
  selectedClientVersion: t('version'),
  port: t('port'),
  uploadRate: t('upload'),
  downloadRate: t('download'),
  targetUploadRate: t('target upload'),
  targetDownloadRate: t('target download'),
  randomizeRates: t('randomization'),
  randomRangePercent: t('random range %'),
  progressiveRatesEnabled: t('progressive rates'),
  completionPercent: t('completion %'),
  stopAtRatioEnabled: t('stop at ratio'),
  stopAtRatio: t('stop ratio'),
};

export function isRoundRate(value) {
  return Number.isFinite(value) && value >= 10 && Number.isInteger(value) && value % 5 === 0;
}

// Stable small number from the id, so a fix always gives the same rates (and tests can rely on it).
function offsetFor(instance, salt = 0) {
  let hash = salt;
  for (const char of String(instance.id)) hash = (hash * 31 + char.charCodeAt(0)) % 9973;
  return 1 + (hash % 4);
}

function effectivelyRandomized(instance) {
  return instance.randomizeRates && instance.randomRangePercent >= MIN_EFFECTIVE_RANDOM_PERCENT;
}

function hasStopCondition(instance) {
  return (
    instance.stopAtRatioEnabled ||
    instance.stopAtUploadedEnabled ||
    // A complete torrent downloads nothing: this condition would never be met
    (instance.stopAtDownloadedEnabled && instance.completionPercent < 100) ||
    instance.stopAtSeedTimeEnabled
  );
}

/** Apply a patch on the model of an instance (not on the stored config). */
export function applyPatch(instance, patch) {
  const next = { ...instance, ...patch };
  if ('selectedClient' in patch) next.client = patch.selectedClient;
  if ('selectedClientVersion' in patch) next.clientVersion = patch.selectedClientVersion;
  return next;
}

function finding(instance, message, patch = {}) {
  return { instance, message, patch };
}

// --- one function per tip ---------------------------------------------------------------

function checkVpn(instances) {
  const synced = instances.filter(instance => instance.vpnPortSync).length;
  return {
    manual: true,
    findings: [],
    detail:
      synced > 0
        ? t(
            '{synced}/{total} torrent(s) follow the VPN forwarded port. Whether the traffic really goes through a VPN cannot be checked from here.',
            { synced, total: instances.length }
          )
        : t(
            'Cannot be checked from here: make sure Rustatio++ runs behind a VPN (see the README).'
          ),
  };
}

function differs(reasons, key) {
  if (reasons.length > 1) return t('client and port differ from {key}', { key });
  return reasons[0] === 'port'
    ? t('port differs from {key}', { key })
    : t('client differs from {key}', { key });
}

function checkHistory(instances, ctx) {
  const groups = findConsistencyIssues(instances, { groupBy: ctx.groupBy });
  const findings = groups.flatMap(group =>
    group.issues.map(issue =>
      finding(issue.instance, differs(issue.reasons, group.key), issue.patch)
    )
  );
  return { findings, groups };
}

function checkRates(instances, ctx) {
  const bandwidth = checkBandwidth(instances, ctx.limits, {
    groupBy: ctx.groupBy,
    includeRandomMargin: ctx.includeRandomMargin,
  });
  const findings = bandwidth.groups
    .filter(group => group.over)
    .flatMap(group =>
      group.patches.map(({ instance, patch }) =>
        finding(instance, t('{key} is over the line limit', { key: group.key }), patch)
      )
    );
  return { findings, bandwidth };
}

function checkRandomize(instances) {
  const findings = instances
    .filter(instance => !effectivelyRandomized(instance))
    .map(instance =>
      finding(instance, t('rates are static'), {
        randomizeRates: true,
        randomRangePercent:
          instance.randomRangePercent >= MIN_EFFECTIVE_RANDOM_PERCENT
            ? instance.randomRangePercent
            : DEFAULT_RANDOM_RANGE,
      })
    );
  return { findings };
}

// The rate starts at half of the configured value and climbs to it, so the peak stays the same.
// A target equal to the rate is climbed to from half of it (see the engine), so the configured
// rates, which the daemon rules compare, are left as they are.
function progressivePatch(instance) {
  return {
    progressiveRatesEnabled: true,
    targetUploadRate: instance.uploadRate,
    targetDownloadRate: instance.downloadRate,
  };
}

// A direction configured at 0 (as the daemon rules do to stop it) must not climb to a target.
function leftoverTargets(instance) {
  const patch = {};
  if (instance.uploadRate <= 0 && instance.targetUploadRate > 0) patch.targetUploadRate = 0;
  if (instance.downloadRate <= 0 && instance.targetDownloadRate > 0) patch.targetDownloadRate = 0;
  return patch;
}

// Torrents at 0 KB/s are included: the daemon can give them a rate at any time.
function checkProgressive(instances) {
  const findings = [];
  for (const instance of instances) {
    if (!instance.progressiveRatesEnabled) {
      const moving = instance.uploadRate > 0 || instance.downloadRate > 0;
      const message = moving
        ? t('starts at full speed')
        : t('no rate yet, but one can be set any time');
      findings.push(finding(instance, message, progressivePatch(instance)));
      continue;
    }
    const patch = leftoverTargets(instance);
    if (Object.keys(patch).length > 0) {
      findings.push(finding(instance, t('climbs although the configured rate is 0'), patch));
    }
  }
  return { findings };
}

const RATE_FIELDS = ['uploadRate', 'downloadRate', 'targetUploadRate', 'targetDownloadRate'];

function checkRound(instances) {
  const findings = [];
  for (const instance of instances) {
    if (effectivelyRandomized(instance)) continue;
    const patch = {};
    RATE_FIELDS.forEach((field, index) => {
      const value = instance[field];
      if (!isRoundRate(value)) return;
      if (field.startsWith('target') && !instance.progressiveRatesEnabled) return;
      // Same offset for a rate and its target, so equal values stay equal
      patch[field] = value - offsetFor(instance, index % 2);
    });
    if (Object.keys(patch).length > 0) {
      const rates = Object.keys(patch)
        .map(field => `${PATCH_LABELS[field]} ${instance[field]}`)
        .join(', ');
      findings.push(finding(instance, t('round rates ({rates} KB/s)', { rates }), patch));
    }
  }
  return { findings };
}

// A torrent that is not complete but never downloads stays stuck at the same percentage while
// it uploads: it looks like a seed that lies about being a leecher.
function checkCompletion(instances) {
  const reached = (instance, direction) =>
    peakRate(instance, direction, { includeRandomMargin: false });
  const findings = instances
    .filter(
      instance =>
        instance.completionPercent < 100 &&
        reached(instance, 'down') <= 0 &&
        reached(instance, 'up') > 0
    )
    .map(instance =>
      finding(
        instance,
        t('uploads at {percent}% without ever downloading', {
          percent: Math.floor(instance.completionPercent),
        }),
        { completionPercent: 100 }
      )
    );
  return { findings };
}

// Lowest ratio at which the engine could stop the torrent with this limit.
function lowestStop(instance, max) {
  const range = instance.randomizeRatio ? (instance.randomRatioRangePercent ?? 0) / 100 : 0;
  return max * (1 - range);
}

function checkOverdo(instances, ctx) {
  const max = ctx.maxStopRatio;
  const findings = [];
  for (const instance of instances) {
    const none = !hasStopCondition(instance);
    // The torrent stops at the first condition it meets: a seed time or an upload limit does not
    // keep its ratio under the limit
    const high = instance.stopAtRatioEnabled && instance.stopAtRatio > max;
    if (!none && !high) continue;

    const patch = none ? { stopAtRatioEnabled: true, stopAtRatio: max } : { stopAtRatio: max };
    // The limit applies to the total ratio: a torrent already past it would stop at once. Left
    // out of the fix, the confirmation lists it apart for the user to decide.
    if (instance.ratio >= lowestStop(instance, max)) {
      const ratio = instance.ratio.toFixed(2);
      const message = t('already at ratio {ratio}: this limit would end it at once', { ratio });
      findings.push({ ...finding(instance, message), stopPatch: patch });
    } else if (none) {
      findings.push(finding(instance, t('no stop condition'), patch));
    } else {
      const ratio = instance.stopAtRatio;
      findings.push(finding(instance, t('ratio limit is {ratio}', { ratio }), patch));
    }
  }
  return { findings };
}

const CHECKS = {
  vpn: checkVpn,
  history: checkHistory,
  rates: checkRates,
  randomize: checkRandomize,
  progressive: checkProgressive,
  round: checkRound,
  completion: checkCompletion,
  overdo: checkOverdo,
};

// Order used to build the "fix everything" proposal: later steps see the earlier fixes, so the
// rates are reduced after they have been made progressive or non-round.
const FIX_ORDER = ['history', 'randomize', 'progressive', 'round', 'completion', 'overdo', 'rates'];

/** Status of a tip: 'ok', 'manual' (cannot be verified) or its own importance when it fails. */
function statusOf(tip, result) {
  if (result.manual) return 'manual';
  return result.findings.length > 0 ? tip.importance : 'ok';
}

/**
 * Evaluate the whole charter. Only the torrents in `instances` are looked at (the page passes
 * every torrent; inactive torrents are checked too, except for the bandwidth).
 */
export function evaluateDetection(instances, ctx) {
  const context = { maxStopRatio: DEFAULT_MAX_STOP_RATIO, groupBy: 'announce', ...ctx };
  return DETECTION_TIPS.map(tip => {
    const result = CHECKS[tip.id](instances, context);
    const findings = result.findings;
    return {
      ...result,
      tip,
      id: tip.id,
      status: statusOf(tip, result),
      findings,
      fixable: findings.filter(entry => Object.keys(entry.patch).length > 0),
    };
  });
}

/** Proposals of one check, one entry per torrent. */
export function proposalsOf(check) {
  return mergeProposals(check.fixable.map(({ instance, patch }) => ({ instance, patch })));
}

/** Fixes that would stop their torrent at once: only applied when the user asks for it. */
export function stoppingOf(checks) {
  return checks
    .flatMap(check => check.findings)
    .filter(entry => entry.stopPatch)
    .map(({ instance, stopPatch }) => ({ instance, patch: stopPatch }));
}

/**
 * Fix everything in one go. The checks are applied one after the other, each one on the
 * result of the previous fixes, then the patches are merged per torrent.
 */
export function proposeAllFixes(instances, ctx, tipIds = FIX_ORDER) {
  let current = instances;
  const all = [];
  for (const id of tipIds) {
    const check = evaluateDetection(current, ctx).find(entry => entry.id === id);
    if (!check) continue;
    const proposals = proposalsOf(check);
    if (proposals.length === 0) continue;
    all.push(...proposals);
    const patches = new Map(proposals.map(({ instance, patch }) => [instance.id, patch]));
    current = current.map(instance =>
      patches.has(instance.id) ? applyPatch(instance, patches.get(instance.id)) : instance
    );
  }
  return mergeProposals(all);
}

/** Worst level reached by each torrent over all the failing checks, by id. */
export function worstImportances(checks) {
  const worst = new Map();
  for (const check of checks) {
    const { importance } = check.tip;
    for (const { instance } of check.findings) {
      const known = worst.get(instance.id);
      if (!known || IMPORTANCE_ORDER[importance] < IMPORTANCE_ORDER[known]) {
        worst.set(instance.id, importance);
      }
    }
  }
  return worst;
}

/** Counts of failing checks per level, for the summary line. */
export function summarize(checks) {
  const failing = checks.filter(check => check.findings.length > 0);
  const byLevel = { critical: 0, high: 0, medium: 0 };
  for (const check of failing) byLevel[check.tip.importance] += 1;
  return {
    failing: failing.length,
    byLevel,
    manual: checks.filter(check => check.manual).length,
    torrents: new Set(failing.flatMap(check => check.findings.map(entry => entry.instance.id)))
      .size,
    fixable: new Set(failing.flatMap(check => check.fixable.map(entry => entry.instance.id))).size,
  };
}

const CLIENT_BEFORE = { selectedClient: 'client', selectedClientVersion: 'clientVersion' };

function shown(value) {
  if (typeof value === 'boolean') return value ? t('on') : t('off');
  return String(value);
}

/** Readable "what changes" lines of a patch: `["upload 50 → 46", "randomization off → on"]`. */
export function describePatch(instance, patch) {
  return Object.entries(patch)
    .filter(([key]) => key in PATCH_LABELS)
    .map(([key, value]) => {
      // A value that means nothing while its option is off: there is no "before" to show
      const unused =
        (key.startsWith('target') && !instance.progressiveRatesEnabled) ||
        (key === 'stopAtRatio' && !instance.stopAtRatioEnabled);
      const before = unused ? undefined : instance[CLIENT_BEFORE[key] ?? key];
      return `${PATCH_LABELS[key]} ${before === undefined ? '' : `${shown(before)} → `}${shown(value)}`;
    });
}
