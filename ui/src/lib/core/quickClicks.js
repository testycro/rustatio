/**
 * Calls `action` after `count` clicks in a row, each one less than `delay` ms after the previous.
 * Returns the click handler.
 */
export function quickClicks(count, action, delay = 500, now = Date.now) {
  let clicks = 0;
  let last = -Infinity;
  return () => {
    const time = now();
    clicks = time - last < delay ? clicks + 1 : 1;
    last = time;
    if (clicks < count) return;
    clicks = 0;
    last = -Infinity;
    action();
  };
}
