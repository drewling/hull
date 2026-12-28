// The full table and all its citations are available without JavaScript.
(() => {
  const table = document.getElementById('matrix');
  const region = table.parentElement;
  const picker = document.getElementById('competitor');
  const buttons = document.querySelector('.move');
  const [prev, next] = buttons.children;
  const cols = [...table.tHead.rows[0].cells].slice(2);
  const narrow = matchMedia('(max-width: 860px)');
  const bands = table.querySelectorAll('.band th');
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');

  function availability() {
    prev.disabled = region.scrollLeft < 1;
    next.disabled = region.scrollLeft + region.clientWidth >= region.scrollWidth - 1;
  }
  // Across the breakpoint the chosen product stays; scrolling it out of view chooses the first one shown.
  function remember() {
    if (narrow.matches || region.classList.contains('pair')) return;
    const width = cols[0].offsetWidth;
    const first = Math.round(region.scrollLeft / width);
    const count = Math.floor((region.clientWidth - cols[0].offsetLeft) / width);
    if (picker.selectedIndex < first || picker.selectedIndex >= first + count) picker.selectedIndex = first;
  }
  function step(dir) {
    region.scrollBy({left:dir * cols[0].offsetWidth, behavior:reduced.matches ? 'instant' : 'smooth'});
  }
  function layout() {
    const compact = narrow.matches;
    region.classList.toggle('pair', compact);
    picker.parentElement.hidden = !compact;
    buttons.hidden = compact;
    for (const row of table.rows) {
      if (row.cells.length === 1) continue;
      cols.forEach((col,i) => row.cells[i+2].hidden = compact && col.id !== picker.value);
    }
    bands.forEach(th => th.colSpan = compact ? 3 : cols.length + 2);
    region.scrollLeft = compact ? 0 : picker.selectedIndex * cols[0].offsetWidth;
    availability();
  }
  function follow() {
    const target = document.getElementById(location.hash.slice(1));
    if (!target) return;
    const index = cols.indexOf(target);
    if (index < 0 && target.id !== 'hull') return;
    if (index >= 0) picker.value = target.id;
    layout();
    region.scrollTop = 0;
    document.querySelector('.matrix-tools').scrollIntoView({block:'start'});
  }
  region.addEventListener('keydown', event => {
    if (event.target !== region || narrow.matches || event.altKey || event.ctrlKey || event.metaKey) return;
    if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      event.preventDefault();
      step(event.key === 'ArrowLeft' ? -1 : 1);
    }
  });
  prev.onclick = () => step(-1);
  next.onclick = () => step(1);
  picker.addEventListener('change', () => {
    history.replaceState(null, '', `#${picker.value}`);
    layout();
  });
  region.addEventListener('scroll', () => { remember(); availability(); }, {passive:true});
  window.addEventListener('resize', availability);
  narrow.addEventListener('change', layout);
  window.addEventListener('hashchange', follow);
  layout();
  if (location.hash) document.fonts.ready.then(follow);
})();
