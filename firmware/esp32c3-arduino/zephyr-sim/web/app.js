'use strict';
const $ = id => document.getElementById(id);
// IN-12: 31 x 21 mm face and 18 mm characters (archived data-book drawing).
// Coordinates use 5 SVG units/mm. Approximate contours from the IN-12B photo set:
// https://www.tube-tester.com/sites/nixie/data/in-12/in-12-comp.jpg
const digitPaths = [
 'M30 5 C18 5 8 25 8 50 C8 75 18 95 30 95 C42 95 52 75 52 50 C52 25 42 5 30 5 Z',
 'M30 5 L30 95',
 'M8 25 C8 13 17 5 30 5 C44 5 52 14 52 26 C52 40 42 49 29 61 C18 71 8 78 8 88 L8 95 L52 95',
 'M8 5 L51 5 L29 40 C42 39 52 49 52 65 C52 84 43 95 29 95 C17 95 9 89 6 79',
 'M43 95 L43 5 L7 66 L55 66',
 null, // Rotated 2 cathode, mirrored horizontally for the requested front view.
 'M43 5 L14 55 C10 62 8 68 8 74 C8 87 17 95 30 95 C44 95 52 85 52 72 C52 58 43 49 30 49 C18 49 8 59 8 73',
 'M7 5 L53 5 L24 95',
 'M24 46 C15 46 10 34 10 24 C10 12 18 5 30 5 C42 5 50 12 50 24 C50 34 45 46 36 46 H24 C14 46 7 59 7 73 C7 87 16 95 30 95 C44 95 53 87 53 73 C53 59 46 46 36 46',
 'M17 95 L46 45 C50 38 52 32 52 26 C52 13 43 5 30 5 C16 5 8 15 8 28 C8 42 17 51 30 51 C42 51 52 41 52 27'
];
const svg = $('clock');
const bulb='M0 42 C0 12 18 0 52.5 0 C87 0 105 12 105 42 L105 113 C105 143 87 155 52.5 155 C18 155 0 143 0 113 Z';
const defs = `<defs>
 <linearGradient id="pcb" x1="0" y1="0" x2="0" y2="1"><stop stop-color="#292b27"/><stop offset="1" stop-color="#10120f"/></linearGradient>
 <linearGradient id="glass"><stop stop-color="#9fc8e8" stop-opacity=".22"/><stop offset=".12" stop-color="#a8cce7" stop-opacity=".06"/><stop offset=".45" stop-color="#95aaa1" stop-opacity=".015"/><stop offset=".85" stop-color="#dbe9e5" stop-opacity=".055"/><stop offset="1" stop-color="#a4c9e7" stop-opacity=".24"/></linearGradient>
 <linearGradient id="glass-edge" x1="0" y1="0" x2=".8" y2="1"><stop stop-color="#aebbb4" stop-opacity=".7"/><stop offset=".3" stop-color="#69766d" stop-opacity=".3"/><stop offset=".75" stop-color="#323f37"/><stop offset="1" stop-color="#9aa79d" stop-opacity=".6"/></linearGradient>
 <linearGradient id="plastic"><stop stop-color="#121510"/><stop offset=".5" stop-color="#1c2019"/><stop offset="1" stop-color="#090c08"/></linearGradient>
 <radialGradient id="warm"><stop stop-color="#ff641b" stop-opacity=".14"/><stop offset="1" stop-color="#ff641b" stop-opacity="0"/></radialGradient>
 <filter id="glow" x="-80%" y="-40%" width="260%" height="180%"><feGaussianBlur stdDeviation="2.2"/></filter>
 <filter id="soft"><feGaussianBlur stdDeviation="8"/></filter>
 <pattern id="mesh" width="8" height="9" patternUnits="userSpaceOnUse"><path d="M0 0H8 M0 0V9" stroke="#080a08" stroke-opacity=".65" stroke-width="1.25"/><path d="M.8 .8H8 M.8 .8V9" stroke="#b3b5a6" stroke-opacity=".45" stroke-width=".55"/></pattern>
 ${digitPaths.map((d,i)=>`<path id="digit-${i}" d="${i===5?digitPaths[2]:d}" ${i===5?'transform="translate(60 0) scale(-1 1) rotate(180 30 50)"':''} fill="none" stroke-linecap="round" stroke-linejoin="round"/>`).join('')}
 </defs>`;
const positions=[101.5,218.5,376.5,493.5,651.5,768.5];
function cathode(i,layer){return `<g id="${layer}-${i}" transform="translate(22.5 27.5)"><use class="bloom" stroke="#ff4b0b" stroke-width="6" filter="url(#glow)"/><use class="wire" stroke="#ff7427" stroke-width="3.1"/><use class="core" stroke="#ffd294" stroke-width="1.2"/></g>`;}
function tube(x,i){return `<g transform="translate(${x} 76)">
 <ellipse cx="52.5" cy="83" rx="70" ry="98" fill="url(#warm)" id="halo-${i}"/>
 <rect x="9" y="164" width="87" height="22" rx="2" fill="#080a08" stroke="#353b30"/>
 ${Array.from({length:7},(_,p)=>`<path d="M${18+p*11} 186v9" stroke="#8a8b78" stroke-width="2.5"/>`).join('')}
 <text x="52.5" y="178" text-anchor="middle" fill="#5f6657" font-size="6" font-family="monospace">К155ИД1</text>
 <path d="${bulb}" fill="#111510" stroke="#697269" stroke-opacity=".5"/>
 <rect x="14" y="16" width="77" height="123" rx="6" fill="#272a23" stroke="#5b6153" stroke-width=".9"/>
 <g stroke="#a09b82" stroke-opacity=".32" fill="none"><path d="M20 21V136 M85 21V136 M18 20L87 135 M87 20L18 135" stroke-width=".7"/><path d="M24 21H81 M24 136H81" stroke-width="2"/></g>
 <g transform="translate(22.5 27.5)" stroke="#8e8270" stroke-opacity=".24" stroke-width=".75">${digitPaths.map((_,d)=>`<use href="#digit-${d}" transform="translate(${(d%3-1)*.7} ${(d%2)*.7})"/>`).join('')}</g>
 ${cathode(i,'old')}${cathode(i,'new')}
 <rect x="15" y="17" width="75" height="121" rx="5" fill="url(#mesh)"/>
 <path d="M16 18L29 9H76L89 18 M16 137L30 147H75L89 137" fill="none" stroke="#939788" stroke-opacity=".45" stroke-width="1.4"/>
 <circle cx="52.5" cy="13" r="4.7" fill="#969388"/><circle cx="52.5" cy="142" r="4.7" fill="#817e72"/>
 <circle cx="52.5" cy="13" r="1.4" fill="#575a50"/><circle cx="52.5" cy="142" r="1.4" fill="#4d5449"/>
 <path d="${bulb}" fill="url(#glass)" stroke="url(#glass-edge)" stroke-width="2.4"/>
 <path d="M7 46C5 20 20 8 43 6 M98 45V103" fill="none" stroke="#d3eaff" stroke-opacity=".42" stroke-width="2.4" stroke-linecap="round"/>
 <path d="M17 141Q51 159 87 140 M13 31Q15 16 33 12" fill="none" stroke="#b2c2b6" stroke-opacity=".24" stroke-width="2"/>
 </g>`;}
function separator(x){return `<g transform="translate(${x} 122)">${[0,1].map(v=>`<g transform="translate(0 ${v*48})"><path d="M-2 7V22 M2 7V22" stroke="#8c8b77" stroke-width="1"/><ellipse cy="0" rx="5.5" ry="9" fill="#3a3024" stroke="#b1a18a" stroke-opacity=".45"/><ellipse class="colon colon-${v===0?'top':'bottom'}" rx="2" ry="4" fill="#ffd29b"/><ellipse class="colon colon-${v===0?'top':'bottom'}" rx="3.5" ry="6" fill="#ff681c" filter="url(#glow)"/></g>`).join('')}</g>`;}
// frame.scad: 9 mm extrusion, WRAPAROUND=2 mm; top lip 2 mm, bottom lip 6 mm.
// Front projection uses 5 SVG units/mm; triangular profile extends in depth.
function sideSupport(mirrored){return `<g ${mirrored?'transform="translate(980 0) scale(-1 1)"':''}>
 <rect x="47" y="61" width="45" height="274" fill="url(#plastic)" stroke="#353d30" stroke-width="1.2"/>
 <path d="M50 64V332 M50 64H89" fill="none" stroke="#57604d" stroke-opacity=".35" stroke-width="1.3"/>
 <path d="M89 64V332" fill="none" stroke="#050704" stroke-width="2"/>
 </g>`;}
svg.innerHTML=defs+`<ellipse cx="490" cy="339" rx="415" ry="10" fill="#050704" opacity=".65" filter="url(#soft)"/>
 <g id="lower-pcb"><path d="M92 266H888V299H92Z" fill="#161a13" stroke="#414936"/><path d="M92 299H888V305H92Z" fill="#090d07" stroke="#3a422f"/></g>
 <rect x="85" y="71" width="810" height="208" rx="3" fill="url(#pcb)" stroke="#454d3c"/>
 ${[96,884].map(x=>`<circle cx="${x}" cy="85" r="3" fill="#0b1008" stroke="#6b7357"/>`).join('')}
 ${Array.from({length:6},(_,i)=>`<g transform="translate(${116+i*128} 284)"><rect width="91" height="9" rx="1" fill="#070a05" stroke="#303829"/>${Array.from({length:9},(_,p)=>`<rect x="${5+p*10}" y="3" width="3" height="3" fill="#74785d"/>`).join('')}</g>`).join('')}
 <g stroke="#677053" stroke-opacity=".13" fill="none">${positions.map(x=>`<path d="M${x+23} 245v24h28v7 M${x+71} 245v19h-17"/>`).join('')}</g>
 ${positions.map(tube).join('')}${separator(349)}${separator(624)}
 ${sideSupport(false)}${sideSupport(true)}
 <text x="490" y="274" fill="#646d56" font-family="monospace" font-size="5.5" letter-spacing="2.5" text-anchor="middle">NIXIESP12</text>`;

for(const id of ['night_start','night_end']) for(let h=0;h<24;h++) $(id).add(new Option(`${String(h).padStart(2,'0')}:00`,h));
for(const id of ['brightness','night_brightness','blend_ms']) $(id).addEventListener('input',()=>$(id+'-value').textContent=$(id).value+(id==='blend_ms'?' ms':'%'));
$('city').addEventListener('change',()=>{if($('city').value)$('timezone').value=$('city').value;else document.querySelector('.advanced').open=true;});
async function api(path,body){const response=await fetch(path,body===undefined?{cache:'no-store'}:{method:'PUT',headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});const data=await response.json();if(!response.ok)throw new Error(data.error||`HTTP ${response.status}`);return data;}
let waitingVersion=0,loaded=false,lastState=null;
function render(state){
 lastState=state;
 const brightness=state.brightness/100, mix=state.mix/1000;
 for(let i=0;i<6;i++){
  // Compositing identical cathodes at partial opacity causes a brightness dip.
  const unchanged=state.previous_digits[i]===state.digits[i];
  for(const [layer,digit,amount] of [['old',state.previous_digits[i],unchanged?0:1-mix],['new',state.digits[i],unchanged?1:mix]]){
   const g=$(`${layer}-${i}`);g.style.opacity=digit===' '?0:brightness*amount;
   if(digit!==' ')for(const use of g.children)use.setAttribute('href',`#digit-${digit}`);
  }
  $('halo-'+i).style.opacity=brightness;
 }
 for(const [name,bit] of [['top',2],['bottom',1]])for(const lamp of document.querySelectorAll('.colon-'+name))lamp.style.opacity=brightness*((state.colons&bit?mix:0)+(state.previous_colons&bit?1-mix:0));
 $('clock').setAttribute('aria-label',`Clock ${state.digits.split('').join(' ')}; brightness ${state.brightness} percent`);
 $('display-text').textContent=state.digits;
 $('mode-label').textContent=(state.date?'Date':'Time')+(state.fixed_time?' · frozen':'');
 $('brightness-label').textContent=`${state.dimmed?'Night · ':''}${state.brightness}%`;
 $('health').textContent=state.stale?'Stale time':'Live';
 const seconds=Math.floor(state.uptime_ms/1000);$('uptime').textContent=seconds<60?`${seconds}s`:`${Math.floor(seconds/60)}m ${seconds%60}s`;
 if(waitingVersion){
  if(state.save_failed){$('save-message').textContent='Save failed. Settings unchanged.';$('save-message').classList.add('error');waitingVersion=0;$('save').disabled=false;}
  else if(state.applied_version>=waitingVersion&&!state.save_pending){$('save-message').textContent='Saved';waitingVersion=0;$('save').disabled=false;}
 }
}
async function load(){const c=await api('/api/config');for(const [key,value] of Object.entries(c)){if($(key)){$(key).value=value;$(key).dispatchEvent(new Event('input'));}}$('city').value=[...$('city').options].some(o=>o.value===c.timezone)?c.timezone:'';loaded=true;$('save').disabled=false;$('save-message').textContent='';}
$('settings').addEventListener('submit',async event=>{event.preventDefault();$('save').disabled=true;$('save-message').classList.remove('error');$('save-message').textContent='Saving…';try{const c=Object.fromEntries(new FormData(event.target));for(const key of ['mode','hour_format','brightness','night_brightness','night_start','night_end','blend_ms'])c[key]=Number(c[key]);const result=await api('/api/config',c);waitingVersion=result.version;}catch(error){$('save-message').textContent=error.message;$('save-message').classList.add('error');$('save').disabled=false;}});
async function simulate(live){try{const date=new Date($('test-time').value);if(!live&&!Number.isFinite(date.getTime()))throw new Error('Choose a date and time.');await api('/api/simulation',{epoch_seconds:live?0:Math.floor(date.getTime()/1000),stale:live?false:$('stale').checked});$('sim-message').textContent=live?'Live':'Frozen';if(live)$('stale').checked=false;}catch(error){$('sim-message').textContent=error.message;}}
$('freeze').addEventListener('click',()=>simulate(false));$('live').addEventListener('click',()=>simulate(true));
const now=new Date();$('test-time').value=new Date(now.getTime()-now.getTimezoneOffset()*60000).toISOString().slice(0,19);
async function poll(){try{if(!loaded)await load();render(await api('/api/status'));$('connection').textContent='Connected';$('connection').className='connection online';}catch(error){$('connection').textContent='Disconnected';$('connection').className='connection offline';$('health').textContent='Paused';}finally{setTimeout(poll,document.hidden?1000:50);}}
poll();
