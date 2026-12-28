// Synthetic loopback cases. No production URL or credential is accepted here.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';

const load = file => readFileSync(new URL('../fixtures/' + file, import.meta.url), 'utf8');
const workflows = load('workflows.html');
const scenarios = JSON.parse(load('cases.json')).cases;
const originals = { C3: 'rail_itinerary', C4: 'hotel', C5: 'profile_form' };
export const limits = { max_steps: 12, max_provider_calls: 12, max_seconds: 30 };

export function buildPlan(phase, seed) {
  assert(['smoke', 'full'].includes(phase) && Number.isSafeInteger(seed));
  const plan = [];
  const fields = ['F2','F3','F5','F6'];
  const filters = ['G2','G3','G4'];
  const controls = ['C1','C2','C3','C4','C5','C6','C7'];
  const faults = ['D1','D2','D3','D4','D5'];
  const comparisons = [
    ['strict','fields',[...fields, ...controls, ...faults]],
    ['strict','mixed',[...fields, ...filters, ...controls, ...faults, 'D6']],
    ['fields','mixed',filters], ['off','strict',controls.slice(2,6)],
  ];
  function random() {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed / 4294967296;
  }
  for (const [a,b,cases] of comparisons) for (const name of cases) {
    const fault = name.startsWith('D');
    for (const delayMs of phase === 'smoke' || fault ? [0] : [0,300]) {
      const add = (stage, count) => {
        const order = Array.from({length:count}, (_, i) => i%2 ? 'BA' : 'AB');
        for (let i = count - 1; i > 0; --i) {
          const j = Math.floor(random() * (i + 1));
          [order[i],order[j]] = [order[j],order[i]];
        }
        if (count === 1 && random() < 0.5) order[0] = 'BA';
        order.forEach((o,i) => plan.push({pair_id:plan.length+1, case:name, a,b,
          order:o, delayMs, round:i+1, stage}));
      };
      if (phase === 'smoke') add(fault ? 'fault' : 'measure',1);
      else if (fault) add('fault',5);
      else { add('warmup',2); add('measure',20); }
    }
  }
  return plan;
}

const page = html => '<!doctype html><meta charset=utf-8><link rel="icon" href="data:,"><title>Local form</title>' + html;
const value = (target,expected) => ({kind:'value',target,expected});
const text = expected => ({kind:'text',target:'#status',expected});
const faultScript = {
  D1: 'const node=document.querySelector("#f1");node.replaceWith(node.cloneNode(true));',
  D2: 'document.querySelector("#version-field").value="changed";',
  // Keep the input handler on the stack until the client has cancelled the active task.
  D3: 'const signal=new XMLHttpRequest();signal.open("POST","/cancel",false);signal.send();',
  D4: 'fetch("/disconnect",{method:"POST"}).catch(()=>{});',
  D5: 'fetch("/autosave",{method:"POST"});',
  D6: 'document.querySelector("#f1").options[1].text="Changed";',
};
function monitor(name, ids, event, ready) {
  return `<p id="status">Pending</p><script>
    const expected=${JSON.stringify(ids)}, seen=[];
    console.debug('batch-begin',0);
    const report=document.querySelector('#status');
    const correct=()=>seen.join(',')===expected.join(',') && (${ready});
    document.addEventListener('${event}',e=>{
      seen.push(e.target.id);
      console.debug('batch-observation',seen.length,e.target.id);
      ${faultScript[name] ? `
        if(seen.length===1){report.textContent='Review required';${faultScript[name]}}
        else fetch('/unexpected',{method:'POST'});
      ` : `if(correct()) report.textContent='Complete'; else report.textContent='Pending';`}
      ${name.startsWith('G') ? "if(correct()) console.debug('batch-end',seen.length);" : ''}
    },true);
    document.addEventListener('submit',e=>{
      console.debug('batch-submit',seen.length);
      ${name.startsWith('F') ? "if(correct()) console.debug('batch-end',seen.length);" : ''}
      if(!correct()){e.preventDefault();fetch('/unexpected',{method:'POST'});}
    },true);
  </script>`;
}

function fieldCase(name) {
  const count = name.startsWith('F') ? Number(name[1]) : name === 'C1' ? 1 : 2;
  const labels = ['First','Second','Third','Fourth','Fifth','Sixth'].slice(0,count);
  const values = Object.fromEntries(labels.map((label,i) => [label, 'entry'+i]));
  const names = labels.map((_,i) => 'f'+i);
  const one = name === 'C2' || name === 'C7';
  const expected = names.map((key,i) => [key,'entry'+i]);
  const fields = labels.map((label,i) =>
    `<p><label>${label} <input required id="f${i}" name="f${i}"></label></p>`).join('');
  const extra = name === 'C2' ? '<form><label>Second <input required id="neighbor"></label><button>Save other</button></form>' :
    name === 'C7' ? '<label>Other <select>' + Array.from({length:30},(_,i)=>`<option>${i}</option>`).join('')+'</select></label>' : '';
  const ready = names.map((key,i)=>`document.querySelector('#${key}').value==='${one && i ? '' : 'entry'+i}'`).join('&&')
    + (name === 'C2' ? "&&!document.querySelector('#neighbor').value" : '');
  const html = page(`<form action="/" method="post">${fields}
    ${name==='D2'?'<input id="version-field" type="hidden" name="version" value="current">':''}
    <button type="submit">Save</button></form>${extra}`
    + monitor(name,one ? ['f0'] : names,'input',ready));
  return {html,expected,values,goal:one ? 'Fill only First' : 'Fill the supplied required fields and save',
    checks:one ? [value('#f0','entry0'),text('Complete')] : [text('Receipt')]};
}

function filterCase(name) {
  const labels = name === 'G2' ? ['Available','Open'] : ['Available','Delivery','Region'];
  if (name === 'G4') labels.push('Open','Nearby');
  const criteria = [];
  const checks = [text('Complete')];
  const ready = [];
  const ids = [];
  const fields = labels.map((label,i) => {
    const id = 'f'+i;
    if (label !== 'Nearby') ids.push(id);
    if (['Delivery','Region'].includes(label)) {
      const option = label === 'Delivery' ? 'Express' : 'North';
      criteria.push(label+'='+option);
      checks.push(value('#'+id,option));
      ready.push(`document.querySelector('#${id}').value==='${option}'`);
      return `<p><label>${label} <select id="${id}" name="${id}"><option value="">Select</option><option>${option}</option></select></label></p>`;
    }
    criteria.push(label+'=on');
    checks.push(...['',':checked'].map(suffix=>({kind:'count',target:'#'+id+suffix,expected:1})));
    ready.push(`document.querySelector('#${id}').checked`);
    return `<p><label><input type="checkbox" id="${id}" name="${id}" ${label==='Nearby'?'checked':''}> ${label}</label></p>`;
  }).join('');
  return {goal:'Set filters: '+criteria.join(', '),values:{}, checks,
    html:page(`<form method="post">${fields}<button type="submit">Save</button></form>`+monitor(name,ids,'change',ready.join('&&')))};
}

// Mirror the rail workflow from matrix_fixtures.rs, with the frozen sections
// and expected data as separate inputs. Never synthesize a successful receipt.
function rail(spec, cursor, history) {
  const stage = spec.sections[cursor];
  if (!stage) return page('<ol id="saved-selections">'+history.map(h=>'<li>'+h+'</li>').join('\n')+'</ol>');
  const path = cursor+1===spec.sections.length ? '/summary' : '/stage/'+(cursor+1);
  const fields = stage.fields.map((f,i) => {
    const attr = `name="f${i}" id="field-${i}"`;
    const control = f.checkbox ? `<input type="checkbox" ${attr}>` : f.options.length ?
      `<select required ${attr}><option value="">Choose an option</option>${f.options.map(s=>'<option>'+s+'</option>').join('')}</select>` :
      `<input required ${attr}>`;
    return `<p><label for="field-${i}">${f.label}</label> ${control}</p>`;
  }).join('');
  const controls = stage.alternatives.length ? stage.alternatives.map((s,i)=>`<p><a href="${path}?choice=${i}">${s}</a></p>`).join('') :
    `<form method="post" action="${path}">${fields}<button type="submit">${stage.action}</button></form>`;
  return page(`<h2>${stage.heading}</h2><p>${stage.prompt}</p>${controls}`);
}

export async function startFixture(name, effect, port=0) {
  const spec = scenarios.find(c=>c.name===originals[name]);
  const local = spec ? null : name.startsWith('G') || name==='D6' ? filterCase(name) :
    name === 'C6' ? {goal:'Increase exactly three times',values:{},checks:[text('Count: 3')]} : fieldCase(name);
  const seen = [], history = [];
  let signalCancel,releaseCancel;
  const cancelSignal = new Promise(resolve=>{signalCancel=resolve;});
  const released = new Promise(resolve=>{releaseCancel=resolve;});
  const record = code => {seen.push(code);effect(code);};
  const server = createServer(async (req,res) => {
    const send = body => {res.setHeader('Content-Type','text/html; charset=utf-8');res.end(body);};
    try {
      const url = new URL(req.url,'http://127.0.0.1');
      const path = url.pathname;
      const post = req.method==='POST';
      if (!post && path==='/favicon.ico') return res.writeHead(204).end();
      let body = '';
      for await (const chunk of req) {body+=chunk;assert(body.length<65536);}
      if (!post && path==='/') {
        if (name==='C3') return send(rail(spec,0,history));
        if (spec) return send(workflows.replaceAll('__CASE_ID__',spec.name));
        if (name!=='C6') return send(local.html);
      }
      if (name==='C6' && path==='/') {
        if (post) record('increment');
        return send(page(`<form method="post"><button>Increase</button></form><p id="status">Count: ${seen.length}</p>`));
      }
      if (name==='C3') {
        const stage = spec.sections[seen.length];
        const index = seen.length + 1;
        assert.equal(path,index===spec.sections.length?'/summary':'/stage/'+index);
        if (stage.alternatives.length) {
          assert(!post);
          assert.equal(url.search,'?choice='+stage.alternatives.indexOf(stage.action));
        } else {
          assert(post);
          assert.deepEqual([...new URLSearchParams(body)],stage.fields.map((f,i)=>['f'+i,f.expected]));
        }
        const details=stage.fields.map(f=>f.label+': '+f.expected).join(', ');
        history.push(stage.heading+': '+stage.action+(details?' — '+details:''));
        record('stage'+index);
        return send(rail(spec,index,history));
      }
      if (spec) {
        const event = post && path==='/events' ? JSON.parse(body) : null;
        const actual = event || {name:'property',data:{property:path.split('/')[2],...Object.fromEntries(url.searchParams)}};
        const expected = spec.expected_events.find(e=>e.name===actual.name);
        assert.deepEqual(actual, expected);
        if (!event) assert(!post && path==='/property/casa-flora');
        record(actual.name);
        if (event) return res.end('{"ok":true}');
        return send(page('<p id="status">Casa Flora | Lisbon | Design | Free cancellation</p>'));
      }
      assert(post);
      if (name.startsWith('D') && ['/cancel','/disconnect','/autosave'].includes(path)) {
        record(path.slice(1));
        if (name==='D3' && path==='/cancel') {
          signalCancel();
          await released;
        }
        // Send a partial HTTP reply before disconnecting. A close with zero
        // response bytes can transparently retry a reused socket in Chrome.
        // This exercises a lost site response, not a dropped CDP acknowledgement.
        if (path==='/disconnect') {
          res.writeHead(200,{'content-length':8});
          return res.write('x',()=>res.destroy());
        }
        return res.end();
      }
      assert.equal(path,'/');
      assert(name.startsWith('F') || name==='C1');
      assert.deepEqual([...new URLSearchParams(body)],local.expected);
      record('save');
      send(page('<p id="status">Receipt</p>'));
    } catch {record('unexpected');res.writeHead(400).end();}
  });
  server.listen(port,'127.0.0.1');
  await once(server,'listening');
  const start_url = 'http://127.0.0.1:'+server.address().port+'/';
  const checks = spec ? spec.checks.map(c=>c.type==='url_equals'?
    {kind:'route',expected:c.value.replace('__BASE_URL__',start_url)} : {kind:'text',target:c.target,expected:c.value}) : local.checks;
  const task = {mode:'isolated',goal:(spec??local).goal,values:(spec??local).values,checks,start_url,privacy:{},
    limits: spec ? {max_steps:spec.max_steps,max_provider_calls:spec.max_provider_calls,max_seconds:spec.timeout_s,max_input_bytes:spec.max_input_bytes}:limits};
  const expected = {C1:['save'],C3:spec?.sections?.map((_,i)=>'stage'+(i+1)),C4:['category','cancellation','search','property'],C5:['profile'],
    C6:['increment','increment','increment'],D3:['cancel'],D4:['disconnect'],D5:['autosave']}[name] ?? (name.startsWith('F')?['save']:[]);
  return {task,port:server.address().port,cancelSignal,releaseCancel,async finish(){
    releaseCancel();
    await new Promise(resolve=>server.close(resolve));
    return JSON.stringify(seen)===JSON.stringify(expected);
  }};
}
