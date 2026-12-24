// The index and release IDs are ordinary links, also usable without JavaScript.
(() => {
  const jump = document.querySelector('.log-jump');
  const summary = jump.querySelector('summary');
  const index = jump.querySelector('nav');
  const input = jump.querySelector('input');
  const empty = jump.querySelector('[role=status]');
  const links = [...index.querySelectorAll('a')];
  if (!links.length) return;
  const notes = links.map(link => document.getElementById(link.hash.slice(1)));
  const compact = matchMedia('(max-width:800px)');
  let active;

  function reveal() {
    if (!jump.open || !active || active.hidden) return;
    const item = active.getBoundingClientRect(), box = index.getBoundingClientRect();
    if (item.top < box.top || item.bottom > box.bottom)
      index.scrollTop += item.top - box.top - (box.height - item.height) / 2;
  }
  function update() {
    if (compact.matches && jump.open) return;
    const line = compact.matches ? 90 : 48;
    let lo = 0, hi = notes.length;
    while (lo + 1 < hi) {
      const mid = (lo + hi) >> 1;
      if (notes[mid].getBoundingClientRect().top <= line) lo = mid;
      else hi = mid;
    }
    if (Math.ceil(scrollY + innerHeight) >= document.documentElement.scrollHeight) lo = notes.length - 1;
    if (active === links[lo]) return;
    active?.removeAttribute('aria-current');
    active = links[lo];
    active.setAttribute('aria-current', 'location');
    summary.querySelector('span').textContent = notes[lo].id;
    if (!compact.matches && !index.matches(':focus-within,:hover') && !input.value) reveal();
  }
  function filter() {
    const query = input.value.trim().toLowerCase();
    let group, found = false;
    for (const item of index.children) {
      if (!item.hash) { group = item; group.hidden = true; continue; }
      const text = [...item.children].map(el => el.textContent).join(' ');
      item.hidden = !text.toLowerCase().includes(query);
      if (!item.hidden) { group.hidden = false; found = true; }
    }
    empty.hidden = found;
    index.scrollTop = 0;
    if (!query) reveal();
  }
  function fit() {
    if (!compact.matches || !jump.open) return;
    const view = window.visualViewport;
    const edge = view ? view.height + view.offsetTop : innerHeight;
    const room = edge - summary.getBoundingClientRect().bottom - 35;
    jump.style.setProperty('--room', `${Math.max(144,room)}px`);
  }
  function layout() {
    jump.open = !compact.matches;
    update();
    reveal();
  }
  jump.classList.add('enhanced');
  input.parentElement.hidden = false;
  layout();
  compact.addEventListener('change', layout);
  input.addEventListener('input', filter);
  jump.addEventListener('toggle', () => {
    if (jump.open) {
      if (compact.matches && summary.getBoundingClientRect().bottom > innerHeight - 260)
        jump.scrollIntoView({block:'start'});
      fit(); reveal();
    } else {
      if (input.value) { input.value = ''; filter(); }
      update();
    }
  });
  index.addEventListener('click', event => {
    const link = event.target.closest('a');
    if (!link || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    if (compact.matches) jump.open = false;
    document.getElementById(link.hash.slice(1)).focus({preventScroll:true});
  });
  jump.addEventListener('keydown', event => {
    if (event.key === 'Escape') {
      event.preventDefault();
      if (input.value) { input.value = ''; filter(); input.focus(); }
      else if (compact.matches) { jump.open = false; summary.focus({preventScroll:true}); }
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      jump.open = true;
      const visible = links.filter(a => !a.hidden);
      const step = event.key === 'ArrowDown' ? 1 : -1;
      const i = visible.indexOf(event.target);
      const next = i < 0 ? (step > 0 ? visible[0] : visible.at(-1)) : visible[i + step];
      (next || input).focus();
    } else if (event.key === 'Enter' && event.target === input) {
      links.find(a => !a.hidden)?.click();
    }
  });
  function dismiss(event) {
    if (compact.matches && jump.open && !jump.contains(event.target)) jump.open = false;
  }
  document.addEventListener('click', dismiss);
  document.addEventListener('focusin', dismiss);
  window.addEventListener('scroll', () => { update(); fit(); }, {passive:true});
  window.addEventListener('resize', () => { update(); fit(); });
  window.visualViewport?.addEventListener('resize', fit);
  window.addEventListener('pageshow', update);
})();
