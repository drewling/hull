// Open eyes follow the pointer. Without one, or with reduced motion, they keep their resting look from site.css.
const eyes = [...document.querySelectorAll('.gaze i')];
const spot = document.querySelector('.button-spot'), button = spot?.querySelector('.download');
const still = matchMedia('(prefers-reduced-motion: reduce)');
const NEAR = 56; // px around the download button where its watcher stops following you and stares at it
let queued = false, seen = false, x = 0, y = 0;
const look = () => {
  if (queued || !seen || still.matches) return;
  queued = true;
  requestAnimationFrame(() => {
    queued = false;
    if (still.matches) return;
    const homes = eyes.map(eye => {
      const guy = eye.parentElement.getBoundingClientRect();
      return [guy.left + eye.offsetLeft + eye.offsetWidth / 2, guy.top + eye.offsetTop + eye.offsetHeight / 2, guy.width];
    });
    let locked = false;
    if (button) {
      const b = button.getBoundingClientRect();
      locked = Math.hypot(Math.max(b.left - x, 0, x - b.right), Math.max(b.top - y, 0, y - b.bottom)) < NEAR;
      spot.classList.toggle('locked', locked);
    }
    eyes.forEach((eye, i) => {
      if (locked && spot.contains(eye)) { eye.style.transform = ''; return; }
      const [left, top, width] = homes[i], dx = x - left, dy = y - top;
      const far = Math.hypot(dx, dy) || 1, reach = Math.min(width * .056, far);
      eye.style.transform = `translate(${dx / far * reach}px,${dy / far * reach}px)`;
    });
  });
};
addEventListener('pointermove', event => { seen = true; x = event.clientX; y = event.clientY; look(); }, {passive: true});
addEventListener('scroll', look, {passive: true});
// The setting can change while the page is open.
still.addEventListener('change', () => {
  if (!still.matches) return look();
  eyes.forEach(eye => { eye.style.transform = ''; });
  spot?.classList.remove('locked');
});
