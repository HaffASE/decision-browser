// Node 20+. All values in this projection are single-line scalars without quoting.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';

const read = file => readFileSync(new URL(file, import.meta.url), 'utf8');
function rows(file) {
  const [header, ...lines] = read(file).trimEnd().split('\n');
  const keys = header.split(',');
  return lines.map(line => {
    assert(!line.includes('"'));
    const values = line.split(',');
    assert.equal(values.length, keys.length, file);
    return Object.fromEntries(keys.map((k,i) => [k, values[i]]));
  });
}
const files = ['attempts.csv', 'journey.csv', 'probe.csv', 'sources.csv', 'prototype.patch', 'verify.mjs'];
assert.equal(read('SHA256SUMS'), files.map(name =>
  createHash('sha256').update(read(name)).digest('hex') + '  ' + name + '\n').join(''));

const probe = rows('probe.csv');
assert.equal(probe.length, 6);
for (const [i,r] of probe.entries()) {
  const enabled = i % 2;
  assert.equal(r.chrome, 'Chrome/159.0.8154.113');
  assert.equal(r.config, enabled ? 'enabled' : 'default');
  assert.deepEqual([+r.pair,+r.first_click,+r.webmcp,+r.events_before_reply,+r.pings],
                   [1+Math.floor(i/2),1,enabled,enabled,3*enabled]);
}
const sum = (group,k) => group.reduce((s,r) => s+Number(r[k]),0);
function median(group,key) {
  const a = group.map(r=>+r[key]).sort((x,y)=>x-y);
  return (a[Math.floor((a.length-1)/2)]+a[Math.floor(a.length/2)])/2;
}
const attempts = rows('attempts.csv');
assert.equal(attempts.length,3026);
const groups = new Map();
function include(key,r) {
  if (!groups.has(key)) groups.set(key,[]);
  groups.get(key).push(r);
}
for (const r of attempts) {
  assert(['0','1'].includes(r.ok));
  assert(['wall','page'].includes(r.clock) && +r.ms>0);
  assert(+r.hits<=+r.needed && +r.calls>=0 && +r.input_tokens>=0);
  include([r.series,r.arm,r.series==='language' ? r.style : ''].filter(Boolean).join('/'),r);
  if (r.series==='threshold' && r.selected==='1') include('threshold/replay',r);
}
assert.equal(new Set(groups.get('threshold/replay').map(r=>r.task+'/'+r.round)).size,208);
console.log('series/arm[/style]  exact  calls  tokens  median_ms  hits  E5');
for (const [key,g] of [...groups].sort(([x],[y])=>x.localeCompare(y))) {
  assert.equal(new Set(g.map(r=>r.clock)).size,1);
  console.log(key, sum(g,'ok')+'/'+g.length, sum(g,'calls'), sum(g,'input_tokens'),
              median(g,'ms').toFixed(1), sum(g,'hits')+'/'+sum(g,'needed'), sum(g,'e5'));
}
for (const [key, expected] of Object.entries({
  'base/hybrid':[18,18,27,12597], 'threshold/replay':[208,208,208,119839],
  'selected/adaptive':[54,54,81,73519], 'language/top3/ru':[72,24,122,102351],
  'transfer/hybrid':[108,102,163,124937], 'compound/compound':[108,102,163,126067]
})) {
  const g=groups.get(key);
  assert.deepEqual([g.length,sum(g,'ok'),sum(g,'calls'),sum(g,'input_tokens')],expected,key);
}
const runs = rows('journey.csv');
assert.equal(runs.length,27);
let errors=0, departures=0;
for (const r of runs) {
  const wrong = r.wrong_with_target_available.split('|').filter(Boolean);
  assert.equal(+r.mcp,1);
  assert.equal(+r.actions,+r.webmcp + +r.dom);
  assert.equal(+r.documents,1 + +r.dom);
  assert.equal(+r.decisions,+r.actions + (1 - +r.saved));
  assert.equal(+r.exact,Number(+r.saved===1 && +r.actions===+r.target && !wrong.length));
  errors += wrong.length;
  departures += wrong.filter(w=>w.includes('.departure.')).length;
}
assert.deepEqual([sum(runs,'webmcp'),sum(runs,'dom'),sum(runs,'decisions'),errors,departures],[64,14,100,8,7]);
console.log('journey  actions_target  exact  saved  decisions  tokens  median_s');
for (const mode of ['full','focused','grounded']) {
  for (const [i,n] of [5,10,20].entries()) {
    const g = runs.filter(r=>r.mode===mode && +r.target===n);
    assert.deepEqual(g.map(r=>r.case).sort(),[1,2,3].map(j=>String(n).padStart(2,'0')+'-'+j));
    assert.deepEqual([sum(g,'exact'),sum(g,'saved')],mode==='full' ? [[1,1],[1,3],[0,1]][i] : [0,0]);
    if (mode!=='full') assert.equal(sum(g,'actions'),0);
    console.log(mode,n,sum(g,'exact'),sum(g,'saved'),sum(g,'decisions'),sum(g,'tokens'),median(g,'elapsed_s'));
  }
}
