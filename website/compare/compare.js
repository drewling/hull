// One table, no nested scrolling. Keep selection across width and hash changes.
(() => {
  const table = document.getElementById('matrix');
  const picker = document.getElementById('competitor');
  const rivals = [...table.tHead.rows[0].cells].slice(2);
  const compact = matchMedia('(max-width:1100px)');
  const wrap = table.closest('.matrix-wrap');
  function layout() {
    for (const row of table.rows) {
      if (row.cells.length === 1) row.cells[0].colSpan = compact.matches ? 3 : rivals.length + 2;
      else rivals.forEach((col,i) => row.cells[i+2].hidden = compact.matches && col.id !== picker.value);
    }
    wrap.classList.add('enhanced');
  }
  function follow() {
    const id = location.hash.slice(1);
    if (rivals.some(col => col.id === id)) picker.value = id;
    layout();
    if (id === 'hull' || id === picker.value) wrap.scrollIntoView();
  }
  picker.addEventListener('change', () => {
    history.replaceState(null, '', `#${picker.value}`);
    layout();
  });
  compact.addEventListener('change', layout);
  window.addEventListener('hashchange', follow);
  layout();
  if (location.hash) document.fonts.ready.then(follow);
})();
