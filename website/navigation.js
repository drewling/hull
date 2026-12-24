// Keep the same links and native disclosures for both layouts.
(() => {
  const header = document.querySelector('.site-header');
  const toggle = header.querySelector('.menu-switch');
  const button = toggle.querySelector('summary');
  const panel = header.querySelector('.main-links');
  const features = header.querySelector('.features');
  const download = header.querySelector('.get');
  const small = matchMedia('(max-width:900px)');
  function sync() {
    panel.inert = small.matches && !toggle.open;
    if (toggle.open) panel.scrollTop = 0;
  }
  function layout() {
    const focused = panel.contains(document.activeElement) || document.activeElement === button;
    toggle.open = false;
    features.open = small.matches;
    if (small.matches) toggle.before(download);
    else panel.after(download);
    sync();
    if (focused) (small.matches ? button : features.querySelector('summary')).focus({preventScroll:true});
  }
  header.classList.add('menu-ready');
  layout();
  small.addEventListener('change', layout);
  // Inert follows the attribute immediately, including rapid reversals.
  new MutationObserver(sync).observe(toggle, {attributes:true, attributeFilter:['open']});
  function dismiss(event) {
    if (small.matches) {
      if (!toggle.open || toggle.contains(event.target) || panel.contains(event.target)) return;
      toggle.open = false;
      if (panel.contains(document.activeElement)) button.focus({preventScroll:true});
    } else if (features.open && !features.contains(event.target)) features.open = false;
  }
  document.addEventListener('click', dismiss);
  document.addEventListener('focusin', dismiss);
  document.addEventListener('keydown', event => {
    const menu = small.matches ? toggle : features;
    if (event.key === 'Escape' && menu.open) {
      menu.open = false;
      menu.querySelector('summary').focus({preventScroll:true});
    }
  });
})();

// LoaderMode::Working in crates/app/src/hull_spinner_motion.rs. Use logo units
// without the loader frame's headroom; only replace the symbol during the hop.
(() => {
  const brand = document.querySelector('.site-header .brand');
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  let direction = 1;
  const hop = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  hop.setAttribute('viewBox', '0 0 150.799 59.531');
  hop.setAttribute('aria-hidden', 'true');
  hop.classList.add('brand-hop');
  hop.innerHTML = `<g>
    <path d="M2.53 0H32.897A2.53 2.53 0 0 1 35.427 2.53V10.582A17.7135 15.714 0 0 1 0 10.582V2.53A2.53 2.53 0 0 1 2.53 0Z"/>
    <rect y="33.235" width="35.427" height="26.296" rx="2.53"/>
  </g>`;
  const symbol = hop.firstElementChild;
  const bowl = symbol.firstElementChild;
  const {sin, PI} = Math;
  const axis = 35.427 / 2, floor = 59.531, shoulder = 10.582;

  function pose(phase) {
    let squash, lift = 0, angle = 0, roll = 0;
    if (phase < .12) {
      squash = .16 * sin(phase / .12 * PI / 2);
    } else if (phase < .42) {
      const air = (phase - .12) / .30;
      lift = 6 * 4 * air * (1 - air);
      angle = direction * 2 * PI * air * air * (3 - 2 * air);
      squash = .16 * Math.max(1 - 5 * air, -.25) * (1 - air);
    } else {
      const rest = (phase - .42) / .58;
      const fade = (1 - rest) ** 2;
      angle = direction * .38 * fade * sin(rest * 4 * PI);
      roll = angle * (26.296 - shoulder);
      squash = .2 * fade ** 2 * sin(rest * 5 * PI);
    }
    // Turn about the shoulder, roll and lift, then squash both pieces about the floor.
    const h = 1 - squash;
    bowl.setAttribute('transform', `translate(${roll} ${-lift}) rotate(${angle * 180 / PI} ${axis} ${shoulder})`);
    symbol.setAttribute('transform', `translate(${axis} ${floor}) scale(${1/h} ${h}) translate(${-axis} ${-floor})`);
  }

  function play() {
    if (hop.isConnected || reduced.matches) return;
    const start = performance.now();
    brand.classList.add('hopping');
    brand.append(hop);
    function frame(now) {
      const phase = Math.max(0, now - start) / 1600;
      if (phase >= 1 || reduced.matches) {
        hop.remove();
        brand.classList.remove('hopping');
        direction *= -1;
        return;
      }
      pose(phase);
      requestAnimationFrame(frame);
    }
    frame(start);
  }
  brand.addEventListener('pointerenter', event => {
    if (event.pointerType === 'mouse') play();
  });
  brand.addEventListener('focus', () => {
    if (brand.matches(':focus-visible')) play();
  });
})();
