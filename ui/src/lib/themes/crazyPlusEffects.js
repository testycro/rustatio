/**
 * The 3D layer of the Crazy Plus theme: extruded "++" flying towards the viewer, and rows and
 * panels tilting under the pointer. Runs together with crazyEffects.js; the styles are in crazy.css.
 *
 * @returns {() => void} removes everything that was added
 */
export function startCrazyPlusEffects() {
  const controller = new AbortController();
  const { signal } = controller;
  const canvas = document.createElement('canvas');
  canvas.id = 'crazy-3d';
  document.body.append(canvas);
  const g = canvas.getContext('2d');

  let width, height;
  const resize = () => {
    width = canvas.width = innerWidth;
    height = canvas.height = innerHeight;
  };
  resize();
  addEventListener('resize', resize, { signal });

  const random = Math.random;
  const spread = () => ({ x: (random() - 0.5) * 2400, y: (random() - 0.5) * 1600 });
  const items = Array.from({ length: 80 }, (_, i) => ({
    ...spread(),
    z: random() * 1400 + 100,
    a: random() * 6,
    b: random() * 6,
    s: 4 + random() * 8,
    color: ['255,208,46', '108,196,255', '94,230,160'][i % 3],
  }));
  // Outline of a plus sign, in units of its half width
  const cross = [
    [-1, -0.33],
    [-0.33, -0.33],
    [-0.33, -1],
    [0.33, -1],
    [0.33, -0.33],
    [1, -0.33],
    [1, 0.33],
    [0.33, 0.33],
    [0.33, 1],
    [-0.33, 1],
    [-0.33, 0.33],
    [-1, 0.33],
  ];

  // Two levels can tilt at once: a window or panel, and the row or menu entry under the pointer
  let panel = null,
    item = null;

  const flatten = element => {
    element?.classList.remove('crazy-tilt');
    if (element) element.style.transform = '';
    element?.querySelectorAll('.bg-popover.fixed').forEach(menu => (menu.style.translate = ''));
  };
  const reset = () => {
    flatten(panel);
    flatten(item);
    panel = item = null;
  };

  const tilt = (element, event) => {
    const box = element.getBoundingClientRect();
    const x = (event.clientX - box.left) / box.width - 0.5;
    const y = (event.clientY - box.top) / box.height - 0.5;
    // The larger the window, the smaller the angle
    const angle = Math.min(10, 3200 / Math.max(box.width, box.height));
    element.style.transform = element.matches('tr')
      ? `perspective(1100px) translateZ(22px) rotateX(${-y * 16}deg) rotateY(${x * 3}deg)`
      : `perspective(1100px) rotateX(${-y * angle}deg) rotateY(${x * angle}deg) translateZ(14px)`;
  };

  let pointerX = 0,
    pointerY = 0;
  addEventListener(
    'pointermove',
    event => {
      pointerX = event.clientX / width - 0.5;
      pointerY = event.clientY / height - 0.5;
      if (event.pointerType === 'touch') return;

      const under = selector => event.target.closest?.(selector);
      // In a dialog, the whole window moves, not the blocks inside it
      const nextPanel =
        under('#app [role="dialog"] > div') ??
        // In full screen, the workflow editor itself: a panel tilted around it would hold it
        under('#app .dm-wf-full') ??
        under('#app .app-rail') ??
        under('#app .bg-card:not(th):not(td):not(tr):not(button)') ??
        null;
      const nextItem = under('#app tbody tr, #app .app-rail nav button') ?? null;

      if (nextPanel !== panel) {
        flatten(panel);
        panel = nextPanel;
        panel?.classList.add('crazy-tilt');
      }
      if (nextItem !== item) {
        flatten(item);
        item = nextItem;
        item?.classList.add('crazy-tilt');
      }
      if (panel) tilt(panel, event);
      if (item) tilt(item, event);
    },
    { signal }
  );
  document.documentElement.addEventListener('pointerleave', reset, { signal });

  let last = 0,
    cameraX = 0,
    cameraY = 0,
    frameId = 0;
  const draw = now => {
    frameId = requestAnimationFrame(draw);
    const dt = Math.min((now - last) / 1000, 0.05);
    last = now;
    if (document.hidden) return;
    // A tilted window becomes the origin of the fixed menus inside it: put them back where
    // their inline position says they should be
    for (const menu of panel?.querySelectorAll('.bg-popover.fixed') ?? []) {
      const { left, top, bottom } = menu.style;
      const seen = menu.getBoundingClientRect();
      const [x, y] = menu.style.translate.split(' ').map(v => parseFloat(v) || 0);
      const wanted = top ? parseFloat(top) : innerHeight - parseFloat(bottom) - seen.height;
      menu.style.translate = `${x + parseFloat(left) - seen.left}px ${(y || 0) + wanted - seen.top}px`;
    }
    g.clearRect(0, 0, width, height);
    // Not over an open dialog
    if (document.querySelector('[role="dialog"]')) return;

    cameraX += (pointerX - cameraX) * 0.06;
    cameraY += (pointerY - cameraY) * 0.06;
    items.sort((a, b) => b.z - a.z);
    for (const item of items) {
      item.z -= 130 * dt;
      item.a += dt * 0.9;
      item.b += dt * 0.6;
      if (item.z < 80) Object.assign(item, spread(), { z: 1500 });

      // One face of the extruded plus sign, rotated then projected
      const face = depth =>
        cross.map(([u, v]) => {
          const x = u * item.s,
            y = v * item.s;
          const x1 = x * Math.cos(item.a) + depth * Math.sin(item.a);
          const z1 = -x * Math.sin(item.a) + depth * Math.cos(item.a);
          const y1 = y * Math.cos(item.b) - z1 * Math.sin(item.b);
          const z2 = y * Math.sin(item.b) + z1 * Math.cos(item.b);
          const scale = 600 / (item.z + z2);
          return [
            width / 2 + (item.x + x1 - cameraX * 500) * scale,
            height / 2 + (item.y + y1 - cameraY * 400) * scale,
          ];
        });
      const near = face(-item.s * 0.3);
      const far = face(item.s * 0.3);
      // Fades in from the distance, and out before reaching the viewer
      const alpha =
        Math.min(1, (1500 - item.z) / 400) * Math.max(0, Math.min(0.75, (item.z - 80) / 300));
      const path = points => {
        g.beginPath();
        points.forEach(([x, y], i) => (i ? g.lineTo(x, y) : g.moveTo(x, y)));
        g.closePath();
      };

      g.lineWidth = 0.7;
      g.strokeStyle = `rgba(${item.color},${alpha})`;
      g.fillStyle = `rgba(${item.color},${alpha * 0.18})`;
      path(far);
      g.stroke();
      g.beginPath();
      near.forEach(([x, y], i) => {
        g.moveTo(x, y);
        g.lineTo(...far[i]);
      });
      g.stroke();
      path(near);
      g.fill();
      g.stroke();
    }
  };
  frameId = requestAnimationFrame(draw);

  return () => {
    controller.abort();
    cancelAnimationFrame(frameId);
    reset();
    canvas.remove();
  };
}
