(()=>{
const deck=document.querySelector('.deck'), keys=[...deck.children], reply=document.querySelector('.reply');
const motion=matchMedia('(prefers-reduced-motion: reduce)');
function reveal(){
  if(motion.matches) return;
  [...reply.children].forEach((line,i)=>{
    line.getAnimations().forEach(animation=>animation.cancel());
    line.animate([{opacity:0,transform:`translateY(${i?10:6}px)`},
                  {opacity:1,transform:'translateY(0)'}],
      {duration:i?300:220,delay:i*55,easing:'cubic-bezier(.2,.78,.16,1)',fill:'backwards'});
  });
}
const firstView=new IntersectionObserver(entries=>{
  if(entries.some(entry=>entry.isIntersecting)){
    firstView.disconnect();
    reveal();
  }
},{threshold:.35});
firstView.observe(reply);
function choose(key){
  if(key.getAttribute('aria-pressed')==='true') return;
  keys.forEach(k=>k.setAttribute('aria-pressed',String(key===k)));
  deck.style.setProperty('--shift',Math.max(-1,Math.min(1,2-keys.indexOf(key)))*16.9+'em');
  reply.querySelector('strong').textContent=key.textContent;
  reply.querySelector('p').textContent=key.dataset.line;
  firstView.disconnect();
  reveal();
}
keys.forEach((key,i)=>{
  key.onclick=()=>choose(key);
  key.onfocus=()=>{if(key.matches(':focus-visible')) choose(key)};
  key.onkeydown=e=>{if(['ArrowLeft','ArrowRight'].includes(e.key)){e.preventDefault();const next=keys[(i+(e.key==='ArrowRight'?1:4))%5];next.focus({preventScroll:true});choose(next)}};
  key.disabled=false;
});
let start;
deck.addEventListener('touchstart',e=>{start=e.touches[0]},{passive:true});
deck.addEventListener('touchend',e=>{
  if(!start)return;
  const end=e.changedTouches[0],dx=end.clientX-start.clientX;
  if(Math.abs(dx)>35 && Math.abs(dx)>Math.abs(end.clientY-start.clientY)){
    const i=keys.findIndex(k=>k.getAttribute('aria-pressed')==='true');
    choose(keys[Math.min(4,Math.max(0,i-Math.sign(dx)))]);
  }
  start=null;
},{passive:true});
})();
