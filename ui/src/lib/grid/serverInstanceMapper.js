import { bytesToGb } from '../core/fakerConfig.js';

// Maps a backend instance (snake_case config) to the camelCase shape used by the UI forms.
export function mapServerInstance(serverInst) {
  const config = serverInst.config || serverInst;
  return {
    id: String(serverInst.id),
    torrent: serverInst.torrent || null,
    selectedClient: config.client_type,
    selectedClientVersion: config.client_version,
    uploadRate: config.upload_rate,
    downloadRate: config.download_rate,
    port: config.port,
    vpnPortSync: config.vpn_port_sync || false,
    completionPercent: config.completion_percent,
    initialUploaded: Math.round((config.initial_uploaded || 0) / (1024 * 1024)),
    initialDownloaded: Math.round((config.initial_downloaded || 0) / (1024 * 1024)),
    effectiveStopAtRatio: config.effective_stop_at_ratio ?? null,
    randomizeRates: config.randomize_rates,
    randomRangePercent: config.random_range_percent,
    updateIntervalSeconds: config.update_interval_seconds ?? 5,
    scrapeInterval: config.scrape_interval ?? 60,
    stopAtRatioEnabled: config.stop_at_ratio !== null,
    stopAtRatio: config.stop_at_ratio || 2.0,
    randomizeRatio: config.randomize_ratio || false,
    randomRatioRangePercent: config.random_ratio_range_percent ?? 10,
    // A limit that is off proposes the usual value: 0 would be reached at once when turned on
    stopAtUploadedEnabled: config.stop_at_uploaded !== null,
    stopAtUploadedGB: bytesToGb(config.stop_at_uploaded) || 10,
    stopAtDownloadedEnabled: config.stop_at_downloaded !== null,
    stopAtDownloadedGB: bytesToGb(config.stop_at_downloaded) || 10,
    stopAtSeedTimeEnabled: config.stop_at_seed_time !== null,
    stopAtSeedTimeHours: (config.stop_at_seed_time || 0) / 3600 || 24,
    idleWhenNoLeechers: config.idle_when_no_leechers || false,
    idleWhenNoSeeders: config.idle_when_no_seeders || false,
    postStopAction: config.post_stop_action || 'idle',
    archiveOnDelete: config.archive_on_delete || false,
    archiveDir: config.archive_dir || '',
    trackerErrorAction: config.tracker_error_action || 'retry',
    progressiveRatesEnabled: config.progressive_rates || false,
    targetUploadRate:
      config.target_upload_rate ?? (config.progressive_rates ? config.upload_rate : 100),
    targetDownloadRate:
      config.target_download_rate ?? (config.progressive_rates ? config.download_rate : 200),
    progressiveDurationHours: (config.progressive_duration || 3600) / 3600,
  };
}
