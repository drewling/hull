// Date links are generated alongside the notes, so deep links also work without JS.
(() => {
  const jump = document.querySelector('.log-jump');
  const index = jump.querySelector('nav');
  const links = [...index.querySelectorAll('a')];
  if (!links.length) return;
  const days = links.map(link => document.getElementById(link.hash.slice(1)));
  const phone = matchMedia('(max-width: 760px)');
  function layout() { jump.open = !phone.matches; }
  layout();
  phone.addEventListener('change', layout);
  index.addEventListener('click', event => {
    if (phone.matches && event.target.closest('a')) jump.open = false;
  });
  function dismiss(event) {
    if (phone.matches && jump.open && !jump.contains(event.target)) jump.open = false;
  }
  document.addEventListener('click', dismiss);
  document.addEventListener('focusin', dismiss);
  jump.addEventListener('keydown', event => {
    if (event.key === 'Escape' && phone.matches) {
      jump.open = false;
      jump.querySelector('summary').focus();
    }
  });
  let active;
  function update() {
    let i = days.length - 1;
    while (i > 0 && days[i].getBoundingClientRect().top > 90) i--;
    if (active === links[i]) return;
    active?.removeAttribute('aria-current');
    active = links[i];
    active.setAttribute('aria-current','location');
    if (phone.matches || index.matches(':focus-within, :hover')) return;
    const box = index.getBoundingClientRect(), item = active.getBoundingClientRect();
    if (item.top < box.top || item.bottom > box.bottom) index.scrollTop += item.top - box.top - box.height / 2;
  }
  update();
  window.addEventListener('scroll', update, {passive:true});
  window.addEventListener('resize', update);
})();
