(() => {
  const plan = JSON.parse(document.getElementById('film-plan').textContent);
  const get = id => document.getElementById(id);
  let animations = [];
  function el(tag, className, text) {
    const node = document.createElement(tag); node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }
  window.videoShow = async (index, settled = false) => {
    const s = plan.scenes[index]; if (!s) throw new Error('Unknown scene '+index);
    animations.forEach(a=>a.cancel());
    get('film-label').textContent=plan.strapline;
    document.body.classList.toggle('code-scene',Boolean(s.code));
    get('scene-title').textContent=s.title;
    get('term').textContent=s.term?'NEW WORDS · '+s.term:'CONNECT THE PIECES';
    get('definition').textContent=s.definition;
    get('film-chapter').textContent=s.chapter;
    get('film-call').textContent=s.call;
    get('takeaway').textContent=s.takeaway;
    get('film-number').textContent=`Slide ${String(index+1).padStart(2,'0')} / ${plan.scenes.length}`;
    const diagram=get('diagram');diagram.replaceChildren();
    const panels=el('div',s.code?'code-panels':s.keys?'key-rows':'panels');
    panels.style.setProperty('--columns',s.code?s.code.length:s.items.length);
    if(s.code){
      for(const block of (s.resolved_code||s.code)){const panel=el('section','code-panel');panel.append(el('h2','code-label',block.label),el('pre','schema-code',block.text));panels.append(panel);}
    }else if(s.keys){
      for(const k of s.keys){const row=el('div','key-row');row.append(el('span','key-label',k.label),el('code','key-name',k.key),el('span','key-state',k.state));panels.append(row);}
    }else for(const [label,text] of s.items){const panel=el('div','panel');panel.append(el('h2','',label),el('div','panel-value',text));panels.append(panel);}
    if(s.bytes){
      const strip=el('div','byte-view'),bar=el('div','byte-strip');
      for(const part of s.bytes.parts){const node=el('div','byte-part'+(part.selected?' selected':''));node.style.flex=String(part.size);node.append(el('span','',part.label),el('small','',part.size+' bytes'));bar.append(node);}
      strip.append(bar,el('p','byte-caption',s.bytes.caption));diagram.append(strip);
    }
    diagram.append(panels);
    if(s.route){
      const route=el('div','route');route.append(el('span','endpoint',s.route[0]));
      const track=el('div','route-track');track.append(el('span','packet',''),el('span','arrowhead','→'));
      route.append(track,el('span','endpoint',s.route[1]));diagram.append(route);
    }
    if(settled) await document.fonts.ready;
    else await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));
    const packet=diagram.querySelector('.packet');animations=[];
    if(!s.code&&!matchMedia('(prefers-reduced-motion: reduce)').matches){
      if(packet)animations.push(packet.animate([{transform:'translateX(0)'},{transform:`translateX(${packet.parentElement.clientWidth-24}px)`}],{duration:900,fill:'both',easing:'ease-in-out'}));
      else animations.push(panels.animate([{transform:'translateY(24px)'},{transform:'translateY(0)'}],{duration:700,fill:'both',easing:'ease-out'}));
    }
    animations.forEach(a=>{a.pause();a.currentTime=0;});
    if(diagram.getBoundingClientRect().bottom>get('film-call').getBoundingClientRect().top-18)throw new Error('Diagram overlaps callout: '+index);
    for(const n of document.querySelectorAll('h1,#definition,.panel-value,.key-name,.schema-code,#film-call,#takeaway'))if(n.scrollHeight>n.clientHeight+2||n.scrollWidth>n.clientWidth+2)throw new Error(`Clipped text in scene ${index}: ${n.textContent}`);
    return {index,title:s.title};
  };
  window.videoFrame=ms=>{animations.forEach(a=>{a.currentTime=Math.min(ms,900);});};
})();
