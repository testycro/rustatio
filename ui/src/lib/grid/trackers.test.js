import assert from 'node:assert/strict';
import { test } from 'node:test';
import { parseTrackerLines, trackerUrls } from './trackers.js';

test('trackerUrls lists the announce URL first, each URL once', () => {
  const torrent = { announce: 'http://a', announce_list: [['http://b'], ['http://a']] };
  assert.deepEqual(trackerUrls(torrent), ['http://a', 'http://b']);
  assert.deepEqual(trackerUrls(null), []);
});

test('parseTrackerLines ignores blank lines and spaces', () => {
  assert.deepEqual(parseTrackerLines(' http://a \r\n\nudp://b\n'), ['http://a', 'udp://b']);
});
