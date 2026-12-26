/**
 * Effects of the Crazy Plus theme: animated background, particles and fireworks.
 * The styles are in crazy.css. Loaded by themeStore only while the theme is selected.
 *
 * @returns {() => void} removes everything that was added
 */
export function startCrazyEffects() {
  const root = document.documentElement;
  const controller = new AbortController();
  const { signal } = controller;
  const back = document.createElement('canvas'),
    front = document.createElement('canvas');
  back.id = 'crazy-back';
  front.id = 'crazy-front';
  document.body.prepend(back);
  document.body.append(front);
  const b = back.getContext('2d'),
    f = front.getContext('2d');
  let w, h;
  const resize = () => {
    const d = Math.min(devicePixelRatio || 1, 1.5);
    w = innerWidth;
    h = innerHeight;
    for (const [c, x] of [
      [back, b],
      [front, f],
    ]) {
      c.width = w * d;
      c.height = h * d;
      x.setTransform(d, 0, 0, d, 0, 0);
    }
  };
  resize();
  addEventListener('resize', resize, { signal });

  const parts = [];
  const stars = Array.from({ length: 90 }, () => ({
    x: Math.random(),
    y: Math.random(),
    s: Math.random() * 1.6 + 0.4,
    v: Math.random() * 0.012 + 0.003,
  }));
  const COLORS = ['#ffd02e', '#5ee6a0', '#6cc4ff', '#fff3b0'];
  const add = p => {
    if (parts.length < 420) parts.push(p);
  };
  const burst = (x, y, n, power = 1) => {
    for (let i = 0; i < n; i++) {
      const a = Math.random() * 6.283,
        v = (60 + Math.random() * 220) * power;
      add({
        x,
        y,
        vx: Math.cos(a) * v,
        vy: Math.sin(a) * v - 60,
        g: 320,
        life: 1,
        decay: 0.8 + Math.random() * 0.7,
        c: COLORS[i % 4],
        plus: i % 3 === 0,
        s: 2 + Math.random() * 2.5,
      });
    }
    add({ x, y, ring: true, life: 1, decay: 2.2 });
  };
  addEventListener('pointerdown', e => burst(e.clientX, e.clientY, 28), { capture: true, signal });
  addEventListener(
    'pointermove',
    e => {
      root.style.setProperty('--mx', e.clientX + 'px');
      root.style.setProperty('--my', e.clientY + 'px');
      add({
        x: e.clientX,
        y: e.clientY,
        vx: (Math.random() - 0.5) * 40,
        vy: 20 + Math.random() * 30,
        g: 0,
        life: 0.7,
        decay: 1.4,
        c: COLORS[(Math.random() * 4) | 0],
        s: 1.5 + Math.random() * 1.5,
      });
    },
    { signal }
  );

  // Sparks fly out of a field while typing, and out of a list when choosing
  addEventListener(
    'input',
    event => {
      const field = event.target;
      const box = field.getBoundingClientRect();
      const typed = field.matches('textarea, input:not([type="checkbox"], [type="radio"])');
      const x = typed ? box.left + Math.random() * box.width : box.left + box.width / 2;
      burst(x, box.top + box.height / 2, typed ? 7 : 26, typed ? 0.5 : 0.9);
      field.classList.remove('crazy-jolt');
      void field.offsetWidth;
      field.classList.add('crazy-jolt');
    },
    { capture: true, signal }
  );

  // A changing figure flashes. A ratio passing a whole number sets off fireworks.
  const whole = new Map();
  const observer = new MutationObserver(list => {
    for (const m of list) {
      const td = m.target.parentElement?.closest('td');
      if (!td) continue;
      td.classList.remove('fx-flash');
      void td.offsetWidth;
      td.classList.add('fx-flash');
      if (td.classList.contains('text-stat-ratio') || /^\d+\.\d\d$/.test(td.textContent.trim())) {
        const n = Math.floor(parseFloat(td.textContent)),
          name = td.parentElement.cells[1]?.textContent.trim();
        if (whole.has(name) && n > whole.get(name)) {
          const r = td.getBoundingClientRect();
          burst(r.x + r.width / 2, r.y + r.height / 2, 50);
        }
        whole.set(name, n);
      }
    }
  });
  observer.observe(document.getElementById('app'), { subtree: true, characterData: true });

  // "++" rise from uploading torrents, more of them at higher rates
  const rising = setInterval(() => {
    // Not over an open dialog
    if (document.hidden || document.querySelector('[role="dialog"]')) return;
    for (const td of document.querySelectorAll('tbody td.text-stat-upload')) {
      const m = td.textContent.trim().match(/^([\d.]+) (KB|MB)\/s/);
      if (!m) continue;
      const kb = +m[1] * (m[2] === 'MB' ? 1024 : 1);
      if (kb <= 0 || Math.random() > Math.min(0.08 + kb / 900, 0.6)) continue;
      let r = td.getBoundingClientRect();
      if (r.right > w)
        r = td.parentElement.querySelector('td.text-stat-upload').getBoundingClientRect();
      add({
        x: r.x + 8 + Math.random() * (r.width - 16),
        y: r.y + r.height / 2,
        vx: (Math.random() - 0.5) * 14,
        vy: -35 - Math.random() * 35,
        g: 0,
        life: 1,
        decay: 0.75,
        c: '#5ee6a0',
        plus: true,
        text: '++',
        s: 2.5,
      });
    }
  }, 180);

  const drawGrid = (g, t) => {
    // Scrolling perspective grid
    {
      const horizon = h * 0.55;
      g.lineWidth = 1;
      for (let i = 0; i < 16; i++) {
        const k = ((i + t * 0.6) % 16) / 16,
          y = horizon + k * k * (h - horizon);
        g.strokeStyle = `rgba(255,208,46,${k * 0.28})`;
        g.beginPath();
        g.moveTo(0, y);
        g.lineTo(w, y);
        g.stroke();
      }
      g.strokeStyle = 'rgba(255,208,46,0.12)';
      for (let i = -14; i <= 14; i++) {
        g.beginPath();
        g.moveTo(w / 2 + i * 18, horizon);
        g.lineTo(w / 2 + i * w * 0.14, h);
        g.stroke();
      }
    }
  };

  let last = 0,
    comet = null,
    raf = 0;
  const frame = now => {
    raf = requestAnimationFrame(frame);
    if (document.hidden) return;
    const dt = Math.min((now - last) / 1000 || 0, 0.05);
    last = now;
    const t = now / 1000;
    b.clearRect(0, 0, w, h);
    // Auroras
    const blobs = [
      ['255,208,46', 0.85, 0.05, 0.11],
      ['70,140,255', 0.15, 0.9, 0.07],
      ['94,230,160', 0.6, 0.75, 0.09],
      ['180,90,255', 0.35, 0.15, 0.06],
    ];
    blobs.forEach(([c, x, y, sp], i) => {
      const cx = (x + Math.sin(t * sp * 3 + i) * 0.18) * w,
        cy = (y + Math.cos(t * sp * 2 + i * 2) * 0.18) * h,
        r = Math.max(w, h) * 0.45;
      const g = b.createRadialGradient(cx, cy, 0, cx, cy, r);
      g.addColorStop(0, `rgba(${c},${0.34})`);
      g.addColorStop(1, `rgba(${c},0)`);
      b.fillStyle = g;
      b.fillRect(0, 0, w, h);
    });
    for (const s of stars) {
      s.y -= s.v * dt * 3;
      if (s.y < 0) s.y = 1;
      b.fillStyle = `rgba(255,243,176,${0.35 + 0.35 * Math.sin(t * 2 + s.x * 30)})`;
      b.fillRect(s.x * w, s.y * h, s.s, s.s);
    }
    // Comet
    if (!comet && Math.random() < dt / 4)
      comet = { x: Math.random() * w * 0.7, y: h * (0.3 + Math.random() * 0.4), k: 0 };
    if (comet) {
      comet.k += dt;
      const x = comet.x + comet.k * 700,
        y = comet.y + comet.k * 220;
      const g = b.createLinearGradient(x - 160, y - 50, x, y);
      g.addColorStop(0, 'rgba(255,208,46,0)');
      g.addColorStop(1, 'rgba(255,240,180,0.9)');
      b.strokeStyle = g;
      b.lineWidth = 2;
      b.beginPath();
      b.moveTo(x - 160, y - 50);
      b.lineTo(x, y);
      b.stroke();
      if (comet.k > 1.4) comet = null;
    }
    // Particles
    f.clearRect(0, 0, w, h);
    // Not over an open dialog
    if (!document.querySelector('[role="dialog"]')) drawGrid(f, t);
    f.font = "700 11px 'Maple Mono', monospace";
    for (let i = parts.length - 1; i >= 0; i--) {
      const p = parts[i];
      p.life -= p.decay * dt;
      if (p.life <= 0) {
        parts.splice(i, 1);
        continue;
      }
      f.globalAlpha = Math.min(1, p.life * 1.4);
      if (p.ring) {
        f.strokeStyle = '#ffd02e';
        f.lineWidth = 3 * p.life;
        f.beginPath();
        f.arc(p.x, p.y, (1 - p.life) * 70, 0, 6.283);
        f.stroke();
        continue;
      }
      p.vy += p.g * dt;
      p.x += p.vx * dt;
      p.y += p.vy * dt;
      f.fillStyle = p.c;
      if (p.text) f.fillText(p.text, p.x, p.y);
      else if (p.plus) {
        f.fillRect(p.x - p.s * 1.6, p.y - p.s / 3, p.s * 3.2, p.s * 0.66);
        f.fillRect(p.x - p.s / 3, p.y - p.s * 1.6, p.s * 0.66, p.s * 3.2);
      } else {
        f.beginPath();
        f.arc(p.x, p.y, p.s * p.life, 0, 6.283);
        f.fill();
      }
    }
    f.globalAlpha = 1;
  };
  raf = requestAnimationFrame(frame);

  return () => {
    controller.abort();
    observer.disconnect();
    clearInterval(rising);
    cancelAnimationFrame(raf);
    back.remove();
    front.remove();
    root.style.removeProperty('--mx');
    root.style.removeProperty('--my');
  };
}
