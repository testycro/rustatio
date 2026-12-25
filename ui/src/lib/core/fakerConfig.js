import { preferredVersion } from '../clients/clientCatalog.js';
export function getCalculatedInitialDownloaded(instance) {
  const torrentSize = instance?.torrent?.total_size || 0;
  const completionPercent = parseFloat(instance?.completionPercent ?? 0);
  return Math.floor((completionPercent / 100) * torrentSize);
}

const BYTES_PER_GB = 1024 * 1024 * 1024;

// The server takes whole bytes and seconds: 1.3 GB or 1.1 h is not one
function gbToBytes(gb) {
  return Math.round(parseFloat(gb) * BYTES_PER_GB);
}

function hoursToSeconds(hours) {
  return Math.round(parseFloat(hours) * 3600);
}

// Without the rounding made by gbToBytes: 1.3, not 1.2999999998
export function bytesToGb(bytes) {
  return Math.round(((bytes || 0) / BYTES_PER_GB) * 1e6) / 1e6;
}

export function buildFakerConfig(instance, clientVersions = {}, opts = {}) {
  const completionPercent = parseFloat(instance.completionPercent ?? 0);
  const initialDownloaded = opts.useCalculatedInitialDownloaded
    ? getCalculatedInitialDownloaded(instance)
    : parseInt(instance.initialDownloaded ?? 0) * 1024 * 1024;

  return {
    upload_rate: parseFloat(instance.uploadRate ?? 50),
    download_rate: parseFloat(instance.downloadRate ?? 100),
    port: parseInt(instance.port ?? 6881),
    vpn_port_sync: opts.isServerMode ? (instance.vpnPortSync ?? false) : false,
    client_type: instance.selectedClient || 'qbittorrent',
    client_version:
      instance.selectedClientVersion ||
      preferredVersion(
        instance.selectedClient || 'qbittorrent',
        clientVersions[instance.selectedClient || 'qbittorrent']
      ) ||
      '',
    initial_uploaded: parseInt(instance.initialUploaded ?? 0) * 1024 * 1024,
    initial_downloaded: initialDownloaded,
    initial_elapsed_secs: Math.max(0, Math.floor(Number(instance.cumulativeSeedTime) || 0)),
    completion_percent: completionPercent,
    num_want: 50,
    randomize_rates: instance.randomizeRates ?? true,
    random_range_percent: parseFloat(instance.randomRangePercent ?? 20),
    randomize_ratio: instance.randomizeRatio ?? false,
    random_ratio_range_percent: parseFloat(instance.randomRatioRangePercent ?? 10),
    stop_at_ratio: instance.stopAtRatioEnabled ? parseFloat(instance.stopAtRatio ?? 2.0) : null,
    effective_stop_at_ratio: instance.stopAtRatioEnabled
      ? (instance.effectiveStopAtRatio ?? null)
      : null,
    stop_at_uploaded: instance.stopAtUploadedEnabled
      ? gbToBytes(instance.stopAtUploadedGB ?? 10)
      : null,
    stop_at_downloaded: instance.stopAtDownloadedEnabled
      ? gbToBytes(instance.stopAtDownloadedGB ?? 10)
      : null,
    stop_at_seed_time: instance.stopAtSeedTimeEnabled
      ? hoursToSeconds(instance.stopAtSeedTimeHours ?? 24)
      : null,
    idle_when_no_leechers: instance.idleWhenNoLeechers ?? false,
    idle_when_no_seeders: instance.idleWhenNoSeeders ?? false,
    post_stop_action: instance.postStopAction || 'idle',
    archive_on_delete: instance.archiveOnDelete ?? false,
    archive_dir: instance.archiveDir?.trim() || null,
    tracker_error_action: instance.trackerErrorAction || 'retry',
    progressive_rates: instance.progressiveRatesEnabled ?? false,
    target_upload_rate: instance.progressiveRatesEnabled
      ? parseFloat(instance.targetUploadRate ?? 100)
      : null,
    target_download_rate: instance.progressiveRatesEnabled
      ? parseFloat(instance.targetDownloadRate ?? 200)
      : null,
    progressive_duration: hoursToSeconds(instance.progressiveDurationHours ?? 1),
    scrape_interval: parseInt(instance.scrapeInterval ?? 60),
    update_interval_seconds: parseInt(instance.updateIntervalSeconds ?? 5),
  };
}
