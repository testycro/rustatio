// Shared Server-Sent Events connection for server mode.
//
// Browsers limit concurrent HTTP/1.1 connections per origin (typically six).
// Opening a separate stream for logs and every instance-event subscriber made
// two tabs enough to exhaust that pool, blocking refreshes and API requests.
// Subscribers now share one multiplexed connection, which is closed as soon as
// the last subscriber unsubscribes.

function parseEvent(event, label) {
  try {
    return JSON.parse(event.data);
  } catch (error) {
    console.error(`Failed to parse ${label}:`, error);
    return null;
  }
}

const RETRY_MIN_MS = 1000;
const RETRY_MAX_MS = 30000;

/**
 * @param {string | (() => Promise<string>)} url - A fixed URL (the browser reconnects by
 *   itself), or a function returning a fresh URL for each connection, e.g. with a single-use
 *   ticket. With a function, a dropped connection is closed and reopened with a new URL.
 */
export function createEventStream(url, Source = globalThis.EventSource) {
  const handlers = {
    log: new Set(),
    instance: new Set(),
  };
  let source = null;
  // Bumped on every close, so a connection still being prepared is dropped
  let generation = 0;
  let connecting = false;
  let retryTimer = null;
  let retryDelay = RETRY_MIN_MS;

  function hasSubscribers() {
    return handlers.log.size > 0 || handlers.instance.size > 0;
  }

  function clearRetry() {
    if (retryTimer) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }
  }

  function scheduleReconnect() {
    clearRetry();
    if (!hasSubscribers()) return;
    retryTimer = setTimeout(() => {
      retryTimer = null;
      connect();
    }, retryDelay);
    retryDelay = Math.min(retryDelay * 2, RETRY_MAX_MS);
  }

  function dispatch(kind, event, label) {
    const parsed = parseEvent(event, label);
    if (parsed === null) return;

    for (const handler of handlers[kind]) {
      handler(parsed);
    }
  }

  function open(resolvedUrl) {
    try {
      source = new Source(resolvedUrl);
    } catch (error) {
      console.error('Failed to open SSE connection:', error);
      source = null;
      return false;
    }

    source.addEventListener('log', event => dispatch('log', event, 'log event'));

    const handleInstance = event => dispatch('instance', event, 'instance event');
    source.addEventListener('instance', handleInstance);
    source.addEventListener('summaries', handleInstance);
    if (typeof url === 'function') {
      source.onopen = () => {
        retryDelay = RETRY_MIN_MS;
      };
    }

    const opened = source;
    source.onerror = error => {
      if (typeof url !== 'function') {
        console.warn('SSE connection error, will retry:', error);
        return;
      }
      // The URL holds a single-use ticket: the browser's own retry would be refused
      console.warn('SSE connection error, reconnecting with a new ticket:', error);
      if (source === opened) {
        opened.close();
        source = null;
        scheduleReconnect();
      }
    };
    return true;
  }

  function connect() {
    if (source || connecting) return;

    if (typeof Source !== 'function') {
      console.error('EventSource is not available in this environment');
      return;
    }

    if (typeof url !== 'function') {
      open(url);
      return;
    }

    const current = generation;
    connecting = true;
    Promise.resolve()
      .then(() => url())
      .then(
        resolvedUrl => {
          connecting = false;
          if (current !== generation || source || !hasSubscribers()) return;
          if (!open(resolvedUrl)) scheduleReconnect();
        },
        error => {
          connecting = false;
          if (current !== generation) return;
          console.warn('Failed to prepare SSE connection, will retry:', error);
          scheduleReconnect();
        }
      );
  }

  function disconnect() {
    generation += 1;
    connecting = false;
    clearRetry();
    retryDelay = RETRY_MIN_MS;
    if (source) {
      source.close();
      source = null;
    }
  }

  function unsubscribe(kind, handler) {
    if (!handlers[kind].delete(handler)) return;

    if (!hasSubscribers()) {
      disconnect();
    }
  }

  function subscribe(kind, handler) {
    handlers[kind].add(handler);
    connect();
    return () => unsubscribe(kind, handler);
  }

  return {
    subscribeLogs: handler => subscribe('log', handler),
    subscribeInstances: handler => subscribe('instance', handler),
    close() {
      handlers.log.clear();
      handlers.instance.clear();
      disconnect();
    },
  };
}
