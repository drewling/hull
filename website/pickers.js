// Preserve native controls until their accessible, local-only replacements are ready.
(() => {
  let current;
  const planner = document.querySelector('[data-routine]');
  if (planner) {
    const note = planner.querySelector('.request');
    function describe() {
      const value = id => planner.querySelector('#r-' + id).value;
      const hour = Number(value('time').split(':')[0]);
      const time = (hour % 12 || 12) + (hour < 12 ? 'am' : 'pm');
      const repeat = value('day');
      const days = repeat === 'Every day' ? 'every day' : 'on ' + (repeat === 'Weekdays' ? 'weekdays' : repeat);
      note.querySelector('span').textContent = 'You, to ' + value('who');
      note.querySelector('b').textContent = `${value('job')} at ${time} ${days}.`;
    }
    planner.addEventListener('change', describe);
    describe();
    note.hidden = false;
  }
  const reduce = matchMedia('(prefers-reduced-motion: reduce)');
  for (const select of document.querySelectorAll('.pick select')) {
    const trigger = document.createElement('button');
    const list = document.createElement('ul');
    const label = select.getAttribute('aria-label');
    trigger.type = 'button';
    trigger.className = 'choice';
    trigger.setAttribute('role', 'combobox');
    trigger.setAttribute('aria-haspopup', 'listbox');
    trigger.setAttribute('aria-expanded', 'false');
    trigger.setAttribute('aria-label', label);
    list.id = select.id + '-list';
    list.className = 'options-pop';
    list.hidden = true;
    list.setAttribute('role', 'listbox');
    list.setAttribute('aria-label', label);
    trigger.setAttribute('aria-controls', list.id);
    let at, prefix = '', lastKey = 0;
    const rows = Array.from(select.options, (option, i) => {
      const row = document.createElement('li');
      row.id = list.id + '-' + i;
      row.setAttribute('role', 'option');
      if (i && option.parentElement !== select.options[i - 1].parentElement) row.dataset.start = '';
      row.innerHTML = '<svg aria-hidden="true"><use href="#check"/></svg>';
      row.prepend(option.text);
      row.addEventListener('pointermove', e => { if (e.pointerType === 'mouse') highlight(i); });
      row.addEventListener('mousedown', e => e.preventDefault());
      row.addEventListener('click', () => commit(i));
      list.append(row);
      return row;
    });
    function sync() {
      trigger.textContent = select.options[select.selectedIndex].text;
      rows.forEach((row,i) => row.setAttribute('aria-selected', String(i === select.selectedIndex)));
    }
    function highlight(i) {
      at = (i + rows.length) % rows.length;
      rows.forEach((row,n) => row.classList.toggle('active', n === at));
      const row = rows[at];
      trigger.setAttribute('aria-activedescendant', row.id);
      if (row.offsetTop < list.scrollTop) list.scrollTop = row.offsetTop - 5;
      if (row.offsetTop + row.offsetHeight > list.scrollTop + list.clientHeight)
        list.scrollTop = row.offsetTop + row.offsetHeight - list.clientHeight + 5;
    }
    function place() {
      const r = trigger.getBoundingClientRect(), gap = 8, edge = 12;
      if (r.bottom <= 0 || r.top >= innerHeight) return close();
      const width = Math.min(innerWidth - edge*2, Math.max(r.width, select.id.startsWith('model-') ? 242 : 190));
      list.style.width = width + 'px';
      const below = innerHeight - r.bottom - gap - edge, above = r.top - gap - edge;
      const up = below < list.scrollHeight && above > below;
      list.style.maxHeight = Math.max(0, up ? above : below) + 'px';
      list.style.left = Math.max(edge, Math.min(r.left, innerWidth - width - edge)) + 'px';
      list.style.top = (up ? r.top - gap - list.offsetHeight : r.bottom + gap) + 'px';
    }
    function open() {
      if (!list.hidden) return;
      current?.close();
      current = {trigger, list, close, place};
      list.hidden = false;
      trigger.setAttribute('aria-expanded', 'true');
      trigger.focus({preventScroll:true});
      place(); highlight(select.selectedIndex);
      if (!reduce.matches) list.animate([{opacity:0,transform:'translateY(3px)'},{opacity:1,transform:'none'}],{duration:130,easing:'ease-out'});
    }
    function close() {
      list.hidden = true; prefix = ''; current = null;
      trigger.setAttribute('aria-expanded','false');
      trigger.removeAttribute('aria-activedescendant');
    }
    function commit(i) {
      select.selectedIndex = i;
      select.dispatchEvent(new Event('change',{bubbles:true}));
      close(); trigger.focus({preventScroll:true});
    }
    trigger.addEventListener('click', () => list.hidden ? open() : close());
    trigger.addEventListener('keydown', e => {
      const k = e.key;
      if (k === 'Tab') { if (!list.hidden) close(); return; }
      if (e.metaKey || e.ctrlKey || e.isComposing) return;
      if (k === 'Escape') { if (!list.hidden) { e.preventDefault(); close(); } return; }
      if (k === 'Enter' || k === ' ') { e.preventDefault(); if (!e.repeat) list.hidden ? open() : commit(at); return; }
      if (['Home','End','ArrowUp','ArrowDown'].includes(k)) {
        e.preventDefault(); open();
        highlight(k === 'Home' ? 0 : k === 'End' ? rows.length-1 : at + (k === 'ArrowUp' ? -1 : 1));
      } else if (k.length === 1 && !e.altKey) {
        e.preventDefault(); open();
        const now = performance.now();
        prefix = (now-lastKey < 600 ? prefix : '') + k.toLowerCase(); lastKey = now;
        const i = rows.findIndex(row => row.textContent.toLowerCase().startsWith(prefix));
        if (i >= 0) highlight(i);
      }
    });
    select.addEventListener('change', sync);
    sync(); document.body.append(list); select.after(trigger); select.hidden = true;
  }
  for (const event of ['pointerdown','focusin']) document.addEventListener(event, e => {
    if (current && !current.trigger.contains(e.target) && !current.list.contains(e.target)) current.close();
  });
  window.addEventListener('resize', () => current?.place());
  window.addEventListener('scroll', () => current?.place(), {passive:true});
  window.addEventListener('blur', () => current?.close());
})();
