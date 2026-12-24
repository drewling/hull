// Local demos only: nothing is sent or stored.
(()=>{
const ask=document.querySelector('.ask'),steps=[...ask.querySelectorAll('.step')];
const show=(name,focus)=>{
  // The sidebar counts follow the one open question.
  document.querySelectorAll('#briefing .rail .count').forEach(count=>count.hidden=name==='done');
  ask.previousElementSibling.textContent=name==='done'?'Answered':'Waiting';
  steps.forEach(step=>{const on=step.dataset.step===name;step.classList.toggle('is-active',on);step.inert=!on});
  ask.querySelector(`[data-step="${name}"] ${focus}`).focus({preventScroll:true});
};
const open=ask.querySelector('.open');
open.addEventListener('click',()=>show('choose','button'));
ask.querySelectorAll('[data-said]').forEach(choice=>choice.addEventListener('click',()=>{
  ask.querySelector('[role=status]').textContent=choice.dataset.said;show('done','.again');
}));
ask.querySelector('.again').addEventListener('click',()=>show('held','.open'));
open.disabled=false;
})();
