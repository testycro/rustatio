// Helpers for resizable side panels. Widths are stored in rem so they follow the interface zoom.

export const RESIZE_STEP_REM = 1;
export const RESIZE_STEP_LARGE_REM = 3;

function round2(value) {
  return Math.round(value * 100) / 100;
}

export function clampWidth(value, min, max) {
  const parsed = typeof value === 'number' ? value : parseFloat(value);
  if (!Number.isFinite(parsed)) return min;
  return Math.min(max, Math.max(min, round2(parsed)));
}

// Returns the stored width (clamped), or null when nothing valid is stored.
export function parseStoredWidth(raw, min, max) {
  if (raw == null || raw === '') return null;
  const parsed = parseFloat(raw);
  if (!Number.isFinite(parsed)) return null;
  return clampWidth(parsed, min, max);
}

export function widthFromDrag({ startWidth, deltaPx, rootFontPx, min, max }) {
  const font = Number.isFinite(rootFontPx) && rootFontPx > 0 ? rootFontPx : 16;
  return clampWidth(startWidth + deltaPx / font, min, max);
}

export function loadStoredWidth(key, min, max) {
  try {
    return parseStoredWidth(localStorage.getItem(key), min, max);
  } catch {
    return null;
  }
}

export function saveStoredWidth(key, value) {
  try {
    localStorage.setItem(key, String(value));
  } catch {
    // localStorage unavailable (private mode, tests)
  }
}
