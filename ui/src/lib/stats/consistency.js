import { groupKeyOf } from './statsModel.js';

// ---------------------------------------------------------------------------
// Client / port consistency
// ---------------------------------------------------------------------------

function clientKeyOf(instance) {
  return `${instance.client}@${instance.clientVersion}`;
}

/**
 * Most frequent value. Ties are broken by the number of active instances, then by the
 * first appearance, so the result is stable. `tie` tells that the choice was not clear-cut.
 */
function pickMajority(members, keyOf) {
  const entries = new Map();
  members.forEach((member, index) => {
    const key = keyOf(member);
    if (!entries.has(key)) entries.set(key, { key, count: 0, active: 0, first: index, member });
    const entry = entries.get(key);
    entry.count += 1;
    if (member.active) entry.active += 1;
  });
  const ranked = [...entries.values()].sort(
    (a, b) => b.count - a.count || b.active - a.active || a.first - b.first
  );
  if (ranked.length === 0) return null;
  const [best, second] = ranked;
  return {
    key: best.key,
    count: best.count,
    member: best.member,
    distinct: ranked.length,
    tie: Boolean(second && second.count === best.count),
  };
}

export function groupInstances(instances, groupBy = 'announce') {
  const groups = new Map();
  for (const instance of instances) {
    const key = groupKeyOf(instance, groupBy);
    if (!key) continue;
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(instance);
  }
  return groups;
}

/**
 * Torrents sharing the same announce URL must use the same client (and version) and the same
 * port. For each group, the majority wins and every minority instance gets a proposed patch.
 * Instances with "VPN port sync" are left out of the port vote and never get a port patch:
 * their port is managed by the VPN.
 */
export function findConsistencyIssues(instances, { groupBy = 'announce' } = {}) {
  const result = [];
  for (const [key, members] of groupInstances(instances, groupBy)) {
    if (members.length < 2) continue;

    const clientMajority = pickMajority(members, clientKeyOf);
    const portVoters = members.filter(member => !member.vpnPortSync && member.port > 0);
    const portMajority = pickMajority(portVoters, member => String(member.port));

    const issues = [];
    for (const member of members) {
      const patch = {};
      const reasons = [];
      if (clientMajority && clientKeyOf(member) !== clientMajority.key) {
        patch.selectedClient = clientMajority.member.client;
        patch.selectedClientVersion = clientMajority.member.clientVersion;
        reasons.push('client');
      }
      if (
        portMajority &&
        !member.vpnPortSync &&
        member.port > 0 &&
        String(member.port) !== portMajority.key
      ) {
        patch.port = portMajority.member.port;
        reasons.push('port');
      }
      if (reasons.length > 0) issues.push({ instance: member, reasons, patch });
    }

    if (issues.length === 0) continue;
    result.push({
      key,
      host: members[0].host,
      count: members.length,
      client: clientMajority && {
        value: clientMajority.member.client,
        version: clientMajority.member.clientVersion,
        count: clientMajority.count,
        distinct: clientMajority.distinct,
        tie: clientMajority.tie,
      },
      port: portMajority && {
        value: portMajority.member.port,
        count: portMajority.count,
        distinct: portMajority.distinct,
        tie: portMajority.tie,
      },
      issues,
    });
  }
  return result.sort((a, b) => b.issues.length - a.issues.length || a.key.localeCompare(b.key));
}

// ---------------------------------------------------------------------------
// Bandwidth per announce URL
// ---------------------------------------------------------------------------

// One decimal is enough, except for small rates: rounded to 0, the torrent would stop for good
const roundDown = value => {
  const precision = value >= 1 ? 10 : 1000;
  return Math.floor(Math.max(0, value) * precision) / precision;
};

// The rate the instance can reach: the configured rate (or the progressive target), plus the
// random margin when the rates are randomized.
export function peakRate(instance, direction, { includeRandomMargin = true } = {}) {
  const up = direction === 'up';
  // A complete torrent downloads nothing, whatever its download rate
  if (!up && instance.completionPercent >= 100) return 0;
  const base =
    instance.progressiveRatesEnabled &&
    (up ? instance.targetUploadRate : instance.targetDownloadRate)
      ? Math.max(
          up ? instance.uploadRate : instance.downloadRate,
          up ? instance.targetUploadRate : instance.targetDownloadRate
        )
      : up
        ? instance.uploadRate
        : instance.downloadRate;
  const margin =
    includeRandomMargin && instance.randomizeRates ? 1 + instance.randomRangePercent / 100 : 1;
  return base * margin;
}

function scalePatch(instance, direction, factor) {
  const patch = {};
  if (direction === 'up') {
    patch.uploadRate = roundDown(instance.uploadRate * factor);
    if (instance.progressiveRatesEnabled && instance.targetUploadRate) {
      patch.targetUploadRate = roundDown(instance.targetUploadRate * factor);
    }
  } else {
    patch.downloadRate = roundDown(instance.downloadRate * factor);
    if (instance.progressiveRatesEnabled && instance.targetDownloadRate) {
      patch.targetDownloadRate = roundDown(instance.targetDownloadRate * factor);
    }
  }
  return patch;
}

/**
 * Sum of the rates of the active instances of each announce URL against the limits (KB/s).
 * A group over the limit gets a proportional reduction of every active instance so the sum
 * lands on the limit. Also returns the grand total (all announce URLs share the same line).
 */
export function checkBandwidth(
  instances,
  limits,
  { groupBy = 'announce', includeRandomMargin = true } = {}
) {
  const opts = { includeRandomMargin };
  const groups = [];
  const total = { up: 0, down: 0 };

  for (const [key, members] of groupInstances(instances, groupBy)) {
    const active = members.filter(member => member.active);
    const up = active.reduce((sum, member) => sum + peakRate(member, 'up', opts), 0);
    const down = active.reduce((sum, member) => sum + peakRate(member, 'down', opts), 0);
    total.up += up;
    total.down += down;

    const overUp = up > limits.uploadKBps;
    const overDown = down > limits.downloadKBps;
    const upFactor = overUp ? limits.uploadKBps / up : 1;
    const downFactor = overDown ? limits.downloadKBps / down : 1;

    const patches = [];
    if (overUp || overDown) {
      for (const member of active) {
        const patch = {
          ...(overUp && peakRate(member, 'up') > 0 ? scalePatch(member, 'up', upFactor) : {}),
          ...(overDown && peakRate(member, 'down') > 0
            ? scalePatch(member, 'down', downFactor)
            : {}),
        };
        // Nothing to propose for a torrent that has no rate to lower
        const lowers = Object.entries(patch).some(([key, value]) => value < member[key]);
        if (lowers) patches.push({ instance: member, patch });
      }
    }

    groups.push({
      key,
      host: members[0].host,
      count: members.length,
      active: active.length,
      up,
      down,
      overUp,
      overDown,
      over: overUp || overDown,
      upFactor,
      downFactor,
      patches,
    });
  }

  groups.sort(
    (a, b) => Number(b.over) - Number(a.over) || b.up - a.up || a.key.localeCompare(b.key)
  );
  return {
    groups,
    total: {
      ...total,
      overUp: total.up > limits.uploadKBps,
      overDown: total.down > limits.downloadKBps,
    },
  };
}

/** Merge several `{ instance, patch }` proposals so each instance appears once. */
export function mergeProposals(proposals) {
  const byId = new Map();
  for (const { instance, patch } of proposals) {
    const entry = byId.get(instance.id) || { instance, patch: {} };
    Object.assign(entry.patch, patch);
    byId.set(instance.id, entry);
  }
  return [...byId.values()];
}
