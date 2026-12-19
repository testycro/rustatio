import { checkBandwidth, findConsistencyIssues, mergeProposals } from './consistency.js';
import { DETECTION_TIPS, IMPORTANCE_ORDER } from './detectionTips.js';

// Checks every torrent against the detection charter (see detectionTips.js). Each check gives
// its findings `{ instance, message, patch }`; a finding without patch has nothing to fix
// automatically. A patch uses the keys of the instance form, like the other fixes.

export const DEFAULT_MAX_STOP_RATIO = 5;
const DEFAULT_RANDOM_RANGE = 20;
const PROGRESSIVE_START_FACTOR = 0.5;
// Below this random range a "randomized" rate is practically static.
const MIN_EFFECTIVE_RANDOM_PERCENT = 5;

const round1 = value => Math.round(value * 10) / 10;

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
    instance.stopAtDownloadedEnabled ||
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
        ? `${synced}/${instances.length} torrent(s) follow the VPN forwarded port. Whether the traffic really goes through a VPN cannot be checked from here.`
        : 'Cannot be checked from here: make sure Rustatio runs behind a VPN (see the README).',
  };
}

function checkHistory(instances, ctx) {
  const groups = findConsistencyIssues(instances, { groupBy: ctx.groupBy });
  const findings = groups.flatMap(group =>
    group.issues.map(issue =>
      finding(
        issue.instance,
        `${issue.reasons.join(' and ')} differ from ${group.key}`,
        issue.patch
      )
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
        finding(instance, `${group.key} is over the line limit`, patch)
      )
    );
  return { findings, bandwidth };
}

function checkRandomize(instances) {
  const findings = instances
    .filter(instance => !instance.randomizeRates)
    .map(instance =>
      finding(instance, 'rates are static', {
        randomizeRates: true,
        randomRangePercent:
          instance.randomRangePercent > 0 ? instance.randomRangePercent : DEFAULT_RANDOM_RANGE,
      })
    );
  return { findings };
}

// The rate starts at half of the configured value and climbs to it, so the peak stays the same.
function progressivePatch(instance) {
  const patch = { progressiveRatesEnabled: true };
  if (instance.uploadRate > 0) {
    patch.targetUploadRate = instance.uploadRate;
    patch.uploadRate = round1(instance.uploadRate * PROGRESSIVE_START_FACTOR);
  }
  if (instance.downloadRate > 0) {
    patch.targetDownloadRate = instance.downloadRate;
    patch.downloadRate = round1(instance.downloadRate * PROGRESSIVE_START_FACTOR);
  }
  return patch;
}

function checkProgressive(instances) {
  const findings = instances
    .filter(
      instance =>
        !instance.progressiveRatesEnabled && (instance.uploadRate > 0 || instance.downloadRate > 0)
    )
    .map(instance => finding(instance, 'starts at full speed', progressivePatch(instance)));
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
      patch[field] = value - offsetFor(instance, index);
    });
    if (Object.keys(patch).length > 0) {
      const shown = Object.keys(patch)
        .map(field => `${field.replace(/Rate$/, '')} ${instance[field]}`)
        .join(', ');
      findings.push(finding(instance, `round rates (${shown} KB/s)`, patch));
    }
  }
  return { findings };
}

// A torrent that is not complete but never downloads stays stuck at the same percentage while
// it uploads: it looks like a seed that lies about being a leecher.
function checkCompletion(instances) {
  const findings = instances
    .filter(
      instance =>
        instance.completionPercent < 100 && instance.downloadRate <= 0 && instance.uploadRate > 0
    )
    .map(instance =>
      finding(
        instance,
        `uploads at ${Math.round(instance.completionPercent)}% without ever downloading`,
        { completionPercent: 100 }
      )
    );
  return { findings };
}

function checkOverdo(instances, ctx) {
  const max = ctx.maxStopRatio;
  const findings = [];
  for (const instance of instances) {
    if (!hasStopCondition(instance)) {
      findings.push(
        finding(instance, 'no stop condition', { stopAtRatioEnabled: true, stopAtRatio: max })
      );
    } else if (
      instance.stopAtRatioEnabled &&
      instance.stopAtRatio > max &&
      !instance.stopAtUploadedEnabled &&
      !instance.stopAtSeedTimeEnabled
    ) {
      findings.push(
        finding(instance, `stops only at ratio ${instance.stopAtRatio}`, { stopAtRatio: max })
      );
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

/** Worst level reached by a torrent over all the failing checks (null when it is clean). */
export function worstImportance(checks, instanceId) {
  let worst = null;
  for (const check of checks) {
    if (!check.findings.some(entry => entry.instance.id === instanceId)) continue;
    if (worst === null || IMPORTANCE_ORDER[check.tip.importance] < IMPORTANCE_ORDER[worst]) {
      worst = check.tip.importance;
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

const PATCH_LABELS = {
  selectedClient: 'client',
  selectedClientVersion: 'version',
  port: 'port',
  uploadRate: 'upload',
  downloadRate: 'download',
  targetUploadRate: 'target upload',
  targetDownloadRate: 'target download',
  randomizeRates: 'randomization',
  randomRangePercent: 'random range %',
  progressiveRatesEnabled: 'progressive rates',
  completionPercent: 'completion %',
  stopAtRatioEnabled: 'stop at ratio',
  stopAtRatio: 'stop ratio',
};

const CLIENT_BEFORE = { selectedClient: 'client', selectedClientVersion: 'clientVersion' };

function shown(value) {
  if (typeof value === 'boolean') return value ? 'on' : 'off';
  return String(value);
}

/** Readable "what changes" lines of a patch: `["upload 50 → 46", "randomization off → on"]`. */
export function describePatch(instance, patch) {
  return Object.entries(patch)
    .filter(([key]) => key in PATCH_LABELS)
    .map(([key, value]) => {
      const before = instance[CLIENT_BEFORE[key] ?? key];
      return `${PATCH_LABELS[key]} ${before === undefined ? '' : `${shown(before)} → `}${shown(value)}`;
    });
}
