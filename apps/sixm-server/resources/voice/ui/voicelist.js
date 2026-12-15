'use strict';
// The talking list, as client.luau sends it: newest on top. Rows are kept by
// player, so only one that comes in slides in; nothing else moves or blinks.
(()=>{
const box=document.getElementById('talkers'),list=document.getElementById('talk'),more=document.getElementById('more');
const rows=new Map();
function row(r){
  let li=rows.get(r.id);
  if(!li){
    li=document.createElement('li');
    const icon=document.createElement('i'),name=document.createElement('span'),d=document.createElement('span');
    icon.setAttribute('aria-hidden','true');name.className='n';d.className='d';
    li.append(icon,name,d);rows.set(r.id,li);
  }
  li.children[1].textContent=String(r.name);
  li.children[2].textContent=Number.isFinite(r.d)?Math.round(r.d)+' m':'';
  li.classList.toggle('off',!r.on);
  return li;
}
function draw(m){
  const want=(Array.isArray(m.rows)?m.rows:[]).filter(r=>r&&Number.isInteger(r.id));
  const ids=new Set(want.map(r=>r.id));
  for(const [id,li] of rows)if(!ids.has(id)){li.remove();rows.delete(id);}
  want.forEach((r,i)=>{const li=row(r);if(list.children[i]!==li)list.insertBefore(li,list.children[i]||null);});
  more.textContent=Number.isInteger(m.more)&&m.more>0?'+'+m.more+' talking':'';
  more.hidden=!more.textContent;
  box.hidden=want.length===0;
}
window.addEventListener('message',({data})=>{
  if(data?.type==='sixm-voicelist'&&data.list&&typeof data.list==='object')draw(data.list);
  else if(data?.type==='sixm-voicelist-hide'){box.hidden=true;list.replaceChildren();rows.clear();}
});
})();
