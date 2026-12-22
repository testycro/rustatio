/**
 * Groups values that arrive in a burst: `handler` gets them all at once, `delayMs` after the
 * first one. Values that arrive while it runs wait for the next call, so calls never overlap.
 */
export function createBatcher(handler, delayMs) {
  let pending = [];
  let timer = null;
  let running = false;
  let stopped = false;

  function schedule() {
    if (stopped || running || timer !== null || pending.length === 0) return;
    timer = setTimeout(flush, delayMs);
  }

  async function flush() {
    timer = null;
    running = true;
    const batch = pending;
    pending = [];
    try {
      await handler(batch);
    } finally {
      running = false;
      schedule();
    }
  }

  return {
    add(value) {
      pending.push(value);
      schedule();
    },
    stop() {
      stopped = true;
      pending = [];
      clearTimeout(timer);
      timer = null;
    },
  };
}
