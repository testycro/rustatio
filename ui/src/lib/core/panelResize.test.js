import assert from 'node:assert/strict';
import test from 'node:test';

import { clampWidth, parseStoredWidth, widthFromDrag } from './panelResize.js';

test('clampWidth keeps values inside the range', () => {
  assert.equal(clampWidth(15, 10, 30), 15);
  assert.equal(clampWidth(2, 10, 30), 10);
  assert.equal(clampWidth(99, 10, 30), 30);
  assert.equal(clampWidth('abc', 10, 30), 10);
});

test('parseStoredWidth returns null for missing or invalid values', () => {
  assert.equal(parseStoredWidth(null, 10, 30), null);
  assert.equal(parseStoredWidth('', 10, 30), null);
  assert.equal(parseStoredWidth('nope', 10, 30), null);
  assert.equal(parseStoredWidth('18.5', 10, 30), 18.5);
  assert.equal(parseStoredWidth('500', 10, 30), 30);
});

test('widthFromDrag converts pixels to rem and clamps', () => {
  const base = { startWidth: 13, rootFontPx: 16, min: 10, max: 30 };
  assert.equal(widthFromDrag({ ...base, deltaPx: 32 }), 15);
  assert.equal(widthFromDrag({ ...base, deltaPx: -1000 }), 10);
  assert.equal(widthFromDrag({ ...base, deltaPx: 1000 }), 30);
  assert.equal(widthFromDrag({ ...base, deltaPx: 16, rootFontPx: 0 }), 14);
});
