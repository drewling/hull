// Local sample only. The HTML already shows the Away result, so it reads without script or motion.
(()=>{
const toggle=document.querySelector('.away-switch'),calls=document.querySelector('.calls'),status=document.querySelector('.away-status');
const yours=calls.querySelector('.yours'),choices=[...yours.querySelectorAll('.choices button')],again=yours.querySelector('.again');
let away=false;
function draw(){
  toggle.setAttribute('aria-checked',String(away));
  calls.dataset.away=away?'on':'off';
  const answered='answered' in yours.dataset;
  yours.querySelector('.waiting span').textContent=away?'Left for you':'Waiting for you';
  status.textContent=away
    ? 'Hull answered 2 · '+(answered?'You answered 1':'1 needs you')
    : (answered?'2 questions waiting for you':'3 questions waiting for you');
}
toggle.addEventListener('click',()=>{away=!away;draw()});
choices.forEach(choice=>choice.addEventListener('click',()=>{
  yours.dataset.answered='';
  yours.querySelector('.done span').textContent=choice.dataset.said;
  draw();again.focus({preventScroll:true});
}));
again.addEventListener('click',()=>{delete yours.dataset.answered;draw();choices[0].focus({preventScroll:true})});
toggle.disabled=false;choices.forEach(choice=>choice.disabled=false);
draw();
})();
