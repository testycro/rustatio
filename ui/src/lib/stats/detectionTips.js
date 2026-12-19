// The detection charter: the guidelines shown in Settings > "Detection tips", shared with the
// Statistics page that checks the torrents against them. One place for the texts, the levels
// and the colors, so both screens always say the same thing.

export const DETECTION_TIPS = Object.freeze([
  {
    id: 'vpn',
    title: 'Use a VPN',
    description:
      'Always use a VPN to hide your real IP. Trackers can correlate your IP with multiple torrents and detect anomalies.',
    importance: 'critical',
  },
  {
    id: 'history',
    title: 'Match Your History',
    description:
      "If you've always used qBittorrent, don't suddenly switch to uTorrent. Stick with the client you've historically used.",
    importance: 'high',
  },
  {
    id: 'rates',
    title: 'Realistic Rates',
    description:
      "Don't set upload rates higher than your actual internet connection supports. A 10 Mbps connection shouldn't seed at 50 MB/s.",
    importance: 'high',
  },
  {
    id: 'randomize',
    title: 'Enable Randomization',
    description:
      'Real torrent transfers have variable speeds. Static rates are a red flag. Always enable rate randomization.',
    importance: 'high',
  },
  {
    id: 'progressive',
    title: 'Use Progressive Rates',
    description:
      'Real peers discover each other gradually. Starting at full speed is unnatural. Enable progressive rate adjustment.',
    importance: 'medium',
  },
  {
    id: 'round',
    title: 'Avoid Round Numbers',
    description:
      'Rates like exactly 100 KB/s or 50 KB/s look suspicious. The randomization feature helps avoid this, but consider setting base rates like 47 or 103 KB/s.',
    importance: 'medium',
  },
  {
    id: 'completion',
    title: 'Match Completion State',
    description:
      'If faking a download, set completion percent appropriately. Reporting 0% downloaded while uploading lots is suspicious.',
    importance: 'medium',
  },
  {
    id: 'overdo',
    title: "Don't Overdo It",
    description:
      'Building ratio slowly over time is safer than hitting 10x ratio in a day. Set stop conditions to limit your session ratio.',
    importance: 'medium',
  },
]);

export const IMPORTANCE_ORDER = Object.freeze({ critical: 0, high: 1, medium: 2 });

export function tipById(id) {
  return DETECTION_TIPS.find(tip => tip.id === id);
}

// Full class names (Tailwind only keeps the classes it can read in the source).
export function importanceColor(importance) {
  switch (importance) {
    case 'critical':
      return 'text-stat-leecher bg-stat-leecher/10';
    case 'high':
      return 'text-stat-ratio bg-stat-ratio/10';
    case 'medium':
      return 'text-blue-500 bg-blue-500/10';
    default:
      return 'text-muted-foreground bg-muted';
  }
}

export function importanceText(importance) {
  switch (importance) {
    case 'critical':
      return 'text-stat-leecher';
    case 'high':
      return 'text-stat-ratio';
    case 'medium':
      return 'text-blue-500';
    default:
      return 'text-muted-foreground';
  }
}

export function importanceLabel(importance) {
  switch (importance) {
    case 'critical':
      return 'Critical';
    case 'high':
      return 'Important';
    case 'medium':
      return 'Recommended';
    default:
      return 'Tip';
  }
}
