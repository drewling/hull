// Local demos on the three feature pages: nothing is sent or stored.
(()=>{
const $=(s,r=document)=>r.querySelector(s),$$=(s,r=document)=>[...r.querySelectorAll(s)];

const desk=$('[data-brief]');
if(desk){
  const send=$('.send',desk),said=$('.under',desk);
  const set=sent=>{
    desk.classList.toggle('waiting',!sent);
    send.textContent=sent?'Start over':'Send to Lead';
    said.textContent=sent?'Lead split the job three ways.':'Press send to see who picks it up.';
    $$('.crew li',desk).forEach(li=>{const line=$('span',li);line.dataset.job??=line.textContent;line.textContent=sent?line.dataset.job:'Ready';$('em',li).textContent=sent?'Working':''});
  };
  send.disabled=false;set(false);
  send.addEventListener('click',()=>set(desk.classList.contains('waiting')));

  const trail=$('.trail'),seg=$('.seg'),explain=$('.explain'),note=$('.msg',trail),modes=$$('button',seg);
  const still=matchMedia('(prefers-reduced-motion: reduce)');
  const place=when=>{
    if(seg.dataset.mode===when)return;
    seg.dataset.mode=trail.dataset.mode=when;
    modes.forEach(o=>o.setAttribute('aria-pressed',String(o.dataset.when===when)));
    const rows=$$('li',trail),was=new Map(rows.map(r=>{const top=r.getBoundingClientRect().top;r.getAnimations().forEach(a=>a.cancel());return[r,top]}));
    // the list keeps its real order, so it reads the same to a screen reader
    if(when==='queue')trail.append(note);else trail.insertBefore(note,$('.now',trail).nextSibling);
    $('span',note).textContent=when==='steer'?'read next':'next turn';
    explain.textContent=when==='steer'?'Builder finishes the button, reads your note, then carries on.':'Builder finishes the job first, then starts again with your note.';
    if(still.matches)return;
    $$('li',trail).forEach(r=>{const by=was.get(r)-r.getBoundingClientRect().top;if(by)r.animate([{transform:`translateY(${by}px)`},{transform:'none'}],{duration:420,easing:'cubic-bezier(.2,.78,.16,1)'})});
  };
  modes.forEach(b=>{b.disabled=false;b.addEventListener('click',()=>place(b.dataset.when))});

  const result=$('[data-result]'),accept=$('.accept',result),state=$('[role=status]',result);
  accept.disabled=false;
  accept.addEventListener('click',()=>{
    const done=result.classList.toggle('accepted');
    accept.textContent=done?'Undo':'Accept';state.textContent=done?'Accepted':'';
  });
}

const box=$('[data-inbox]');
if(box){
  const rows=$$('[data-row]',box),cards=$$('[data-q]',box),clear=$('.clear',box),left=$('.left',box),said=$('[data-inbox-status]');
  const answers=new Map();
  const show=(i,focus)=>{
    cards.forEach((c,n)=>{
      c.hidden=n!==i;
      const field=$('input',c);
      if(c.hidden && answers.has(n) && field.value===answers.get(n)){
        field.value='';$('.own button',c).disabled=true;
      }
    });clear.hidden=i>=0;
    rows.forEach((r,n)=>n===i?r.setAttribute('aria-current','true'):r.removeAttribute('aria-current'));
    if(i>=0 && answers.has(i)){
      const card=cards[i],input=$('input',card),value=answers.get(i);
      if(!input.value && !$$('.opt',card).some(o=>o.textContent===value)){
        input.value=value;
        $('.own button',card).disabled=false;
      }
    }
    if(focus)$('h2',i<0?clear:cards[i]).focus({preventScroll:true});
  };
  const paint=()=>{
    left.textContent=rows.length-answers.size;
    rows.forEach((r,i)=>{r.classList.toggle('did',answers.has(i));$('em',r).textContent=answers.get(i)||''});
    cards.forEach((c,i)=>{
      $$('.opt',c).forEach(o=>o.setAttribute('aria-pressed',String(answers.get(i)===o.textContent)));
    });
  };
  const answer=(i,text)=>{
    $('input',cards[i]).value='';$('.own button',cards[i]).disabled=true;answers.set(i,text);paint();said.textContent='Answered: '+text;
    const next=rows.findIndex((_,n)=>!answers.has(n));show(next,true);
  };
  rows.forEach((r,i)=>{r.disabled=false;r.addEventListener('click',()=>show(i))});
  cards.forEach((c,i)=>{
    $$('.opt',c).forEach(o=>{o.disabled=false;o.addEventListener('click',()=>answer(i,o.textContent))});
    const own=$('.own',c),input=$('input',own),go=$('button',own);
    const submit=()=>{const text=input.value.trim();if(!text)return;input.value='';go.disabled=true;answer(i,text)};
    input.disabled=false;
    input.addEventListener('input',()=>go.disabled=!input.value.trim());
    // Enter while an input method is composing picks a character, not an answer.
    input.addEventListener('keydown',e=>{if(e.key==='Enter'&&!e.isComposing){e.preventDefault();submit()}});
    go.addEventListener('click',submit);
  });
  box.addEventListener('keydown',e=>{
    if(e.target.matches('input')||e.metaKey||e.ctrlKey||!['j','k'].includes(e.key))return;
    const at=cards.findIndex(c=>!c.hidden),to=Math.max(0,Math.min(rows.length-1,at+(e.key==='j'?1:-1)));
    show(to);rows[to].focus({preventScroll:true});
  });
  $('.again',box).addEventListener('click',()=>{
    answers.clear();paint();$$('.own',box).forEach(o=>{$('input',o).value='';$('button',o).disabled=true});said.textContent='';show(0,true);
  });
}

const hub=$('[data-hub]');
if(hub){
  const switches=$$('[role=switch]',hub);
  switches.forEach(s=>{s.disabled=false;s.addEventListener('click',()=>{
    s.setAttribute('aria-checked',String(s.getAttribute('aria-checked')!=='true'));
    const n=switches.filter(o=>o.getAttribute('aria-checked')==='true').length;
    const text=n===1?'1 tool':n+' tools';
    $$('.reach span',hub).forEach(e=>e.textContent=text);
    hub.classList.toggle('none',!n);
    $('[role=status]',hub).textContent='Every agent has '+text;
  })});
}
})();
