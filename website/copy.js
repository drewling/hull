// Copies the Homebrew command; says so if the browser refuses.
(()=>{
const brew=document.querySelector('.brew'),copy=brew.querySelector('button'),said=brew.querySelector('[role=status]');
let timer;
copy.addEventListener('click',async()=>{
  clearTimeout(timer);
  let result='Copied';
  try{await navigator.clipboard.writeText(brew.querySelector('code').textContent)}catch{result='Not copied'}
  copy.textContent=said.textContent=result;
  timer=setTimeout(()=>{copy.textContent='Copy';said.textContent=''},1800);
});
copy.disabled=false;
})();
