<script>
  import { t } from '$lib/i18n/index.js';
  import { cn } from '$lib/core/utils.js';
  import {
    RESIZE_STEP_LARGE_REM,
    RESIZE_STEP_REM,
    clampWidth,
    widthFromDrag,
  } from '$lib/core/panelResize.js';

  // Vertical drag handle on the right edge of a panel. Width is in rem.
  let {
    width = $bindable(),
    min,
    max,
    defaultWidth,
    label = t('Resize panel'),
    dragging = $bindable(false),
    onCommit = () => {},
    class: className = '',
  } = $props();

  let startX = 0;
  let startWidth = 0;
  let rootFontPx = 16;

  function onPointerDown(event) {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    startX = event.clientX;
    startWidth = width;
    rootFontPx = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
    dragging = true;
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
  }

  function onPointerMove(event) {
    if (!dragging) return;
    width = widthFromDrag({
      startWidth,
      deltaPx: event.clientX - startX,
      rootFontPx,
      min,
      max,
    });
  }

  function onPointerEnd(event) {
    if (!dragging) return;
    dragging = false;
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    if (event.currentTarget.hasPointerCapture?.(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    onCommit(width);
  }

  function setWidth(next) {
    width = clampWidth(next, min, max);
    onCommit(width);
  }

  function onKeydown(event) {
    const step = event.shiftKey ? RESIZE_STEP_LARGE_REM : RESIZE_STEP_REM;
    if (event.key === 'ArrowLeft') setWidth(width - step);
    else if (event.key === 'ArrowRight') setWidth(width + step);
    else if (event.key === 'Home') setWidth(min);
    else if (event.key === 'End') setWidth(max);
    else return;
    event.preventDefault();
  }
</script>

<!-- A focusable separator is the ARIA "window splitter" pattern -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
  role="separator"
  aria-orientation="vertical"
  aria-label={label}
  aria-valuenow={Math.round(width)}
  aria-valuemin={min}
  aria-valuemax={max}
  tabindex="0"
  title={t('{label} (double-click to reset)', { label })}
  class={cn(
    'absolute inset-y-0 right-0 z-10 w-1.5 cursor-col-resize touch-none outline-none transition-colors',
    'hover:bg-primary/40 focus-visible:bg-primary/60',
    dragging && 'bg-primary/60',
    className
  )}
  onpointerdown={onPointerDown}
  onpointermove={onPointerMove}
  onpointerup={onPointerEnd}
  onpointercancel={onPointerEnd}
  onkeydown={onKeydown}
  ondblclick={() => setWidth(defaultWidth)}
></div>
