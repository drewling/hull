// One list of ordinary fragment links. Move it into a modal on small screens
// without changing the height of the document or the reader's scroll position.
(() => {
  const jump = document.querySelector('.log-jump');
  const button = jump.querySelector('.log-toggle');
  const dialog = jump.querySelector('dialog');
  const panel = jump.querySelector('.log-panel');
  const index = panel.querySelector('nav');
  const input = panel.querySelector('input');
  const empty = panel.querySelector('[role=status]');
  const links = [...index.querySelectorAll('a')];
  if (!links.length) return;
  const notes = links.map(a => document.getElementById(a.hash.slice(1)));
  const terms = links.map((a,i) => [a.firstElementChild.textContent, notes[i].id,
    a.lastElementChild.textContent, notes[i].querySelector('time').textContent].join(' ').toLowerCase());
  const phone = matchMedia('(max-width:900px)');
  let current;

  function reveal() {
    if (!current || current.hidden || !index.clientHeight) return;
    const item = current.getBoundingClientRect(), box = index.getBoundingClientRect();
    if (item.top < box.top || item.bottom > box.bottom)
      index.scrollTop += item.top - box.top - (box.height - item.height) / 2;
  }
  function update() {
    let low = 0, high = notes.length;
    while (low + 1 < high) {
      const mid = (low + high) >> 1;
      if (notes[mid].getBoundingClientRect().top <= (phone.matches ? 96 : 52)) low = mid;
      else high = mid;
    }
    if (Math.ceil(scrollY + innerHeight) >= document.documentElement.scrollHeight) low = notes.length - 1;
    if (current === links[low]) return;
    current?.removeAttribute('aria-current');
    current = links[low];
    current.setAttribute('aria-current','location');
    button.querySelector('span').textContent = notes[low].id;
    if (!index.matches(':hover,:focus-within') && !input.value) reveal();
  }
  function filter() {
    const words = input.value.trim().toLowerCase().split(/\s+/);
    let month, i = 0, found = false;
    for (const el of index.children) {
      if (!el.hash) { month = el; month.hidden = true; continue; }
      el.hidden = !words.every(word => terms[i].includes(word));
      if (!el.hidden) { found = true; month.hidden = false; }
      i++;
    }
    empty.hidden = found;
    index.scrollTop = 0;
    if (!input.value) reveal();
  }
  function layout() {
    if (dialog.open) dialog.close();
    button.hidden = !phone.matches;
    (phone.matches ? dialog : jump).append(panel);
    update(); reveal();
  }
  input.parentElement.hidden = false;
  jump.classList.add('enhanced');
  layout();
  phone.addEventListener('change', layout);
  button.addEventListener('click', () => { dialog.showModal(); reveal(); });
  dialog.querySelector('button').addEventListener('click', () => dialog.close());
  dialog.addEventListener('click', event => {
    const r = dialog.getBoundingClientRect();
    if (event.target === dialog && (event.clientX < r.left || event.clientX > r.right ||
        event.clientY < r.top || event.clientY > r.bottom)) dialog.close();
  });
  dialog.addEventListener('close', () => { input.value = ''; filter(); });
  input.addEventListener('input', filter);
  index.addEventListener('click', event => {
    const link = event.target.closest('a');
    if (!link || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    if (dialog.open) dialog.close();
    document.getElementById(link.hash.slice(1)).focus({preventScroll:true});
  });
  jump.addEventListener('keydown', event => {
    if (event.key === 'Escape') {
      event.preventDefault();
      if (input.value) { input.value = ''; filter(); input.focus(); }
      else if (dialog.open) dialog.close();
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      if (event.target === button) button.click();
      const visible = links.filter(a => !a.hidden);
      const step = event.key === 'ArrowDown' ? 1 : -1;
      const i = visible.indexOf(event.target);
      const next = i < 0 ? (step > 0 ? visible[0] : visible.at(-1)) : visible[i + step];
      (next || input).focus();
    } else if (event.key === 'Enter' && event.target === input) {
      links.find(a => !a.hidden)?.click();
    }
  });
  window.addEventListener('scroll', update, {passive:true});
  window.addEventListener('resize', update);
  window.addEventListener('pageshow', update);
  document.fonts.ready.then(update);
})();
