/** Every tracker URL of a torrent, the announce URL first. */
export function trackerUrls(torrent) {
  const all = [torrent?.announce, ...(torrent?.announce_list ?? []).flat()];
  return [...new Set(all.filter(Boolean))];
}

export function parseTrackerLines(text) {
  return String(text)
    .split('\n')
    .map(line => line.trim())
    .filter(Boolean);
}
