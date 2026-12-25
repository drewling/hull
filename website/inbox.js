// Local visual demo only: no form, request, navigation or external submit.
const demo = document.querySelector('.decision');
const choices = [...demo.querySelectorAll('input[type="radio"]')];
const response = demo.querySelector('textarea');
const answer = demo.querySelector('.answer');
const retry = demo.querySelector('.retry');
const fields = demo.querySelector('.answering');
const reply = demo.querySelector('.answered');
const statusText = reply.querySelector('[role="status"]');
const selected = document.querySelector('.chosen');
const count = document.querySelector('.tabs small');

function currentAnswer() {
  return response.value.trim() || choices.find(choice => choice.checked)?.value;
}
function show(active, inactive) {
  inactive.classList.remove('is-active');
  inactive.setAttribute('aria-hidden', 'true');
  inactive.inert = true;
  active.inert = false;
  active.setAttribute('aria-hidden', 'false');
  active.classList.add('is-active');
}
response.addEventListener('input', () => {
  if (response.value.trim()) choices.forEach(choice => choice.checked = false);
  answer.disabled = !currentAnswer();
});
choices.forEach(choice => choice.addEventListener('change', () => {
  response.value = '';
  answer.disabled = false;
}));
answer.addEventListener('click', () => {
  const value = currentAnswer();
  if (!value) return;
  statusText.textContent = 'Your answer: ' + value;
  show(reply, fields);
  count.textContent = '1';
  selected.hidden = true;
  retry.focus({preventScroll:true});
});
retry.addEventListener('click', () => {
  response.value = '';
  choices[0].checked = true;
  statusText.textContent = '';
  count.textContent = '2';
  selected.hidden = false;
  show(fields, reply);
  choices[0].focus({preventScroll:true});
});
answer.disabled = !currentAnswer();
demo.disabled = false;
