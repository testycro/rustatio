/**
 * Groups the summaries pushed by the backend. A bulk action sends one event per torrent, and
 * each one makes the whole list be filtered, sorted and drawn again.
 *
 * The first event goes through at once (a single action shows immediately); those that follow
 * within `delayMs` are merged into one, the latest summary of each instance being kept. Other
 * events are never delayed, and never overtake the summaries received before them.
 */
export function coalesceSummaries(callback, delayMs = 150) {
  let pending = new Map();
  let timer = null;

  function deliver() {
    if (pending.size === 0) return false;
    const instances = [...pending.values()];
    pending = new Map();
    callback({ type: 'summaries', instances });
    return true;
  }

  function onTimer() {
    // Quiet again when nothing came: the next event goes through at once
    timer = null;
    if (deliver()) timer = setTimeout(onTimer, delayMs);
  }

  return {
    push(event) {
      if (event.type !== 'summaries' || !Array.isArray(event.instances)) {
        deliver();
        callback(event);
        return;
      }
      for (const summary of event.instances) {
        if (summary?.id != null) pending.set(String(summary.id), summary);
      }
      if (timer === null) {
        deliver();
        timer = setTimeout(onTimer, delayMs);
      }
    },
    stop() {
      clearTimeout(timer);
      timer = null;
      pending = new Map();
    },
  };
}
