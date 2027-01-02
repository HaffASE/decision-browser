import test from 'node:test';
import assert from 'node:assert/strict';
import {parkingPlan, parkingSearch} from './research-routes.mjs';

const maps='https://www.google.com/maps/';
const card=(name,type,address)=>[name,name,type,address,'Open'].join('\n');
const point=a=>card('Plug','Electric vehicle charging station',a);
const screen=(page,url,body)=>({page,url,body,mode:'screen'});
const source=screen(2,maps+'search/EV',[...['1 A','2 B','3 C','2 B'].map(point)].join('\n'));
function setup() {
  return {pages:[source],origin:'Museum, City',locality:'City',attempted:[],
    names:{'p2.2':'Plug','p7.1':'Deck'},opened:[]};
}
function visit(state,body,phase='routes') {
  const plan=parkingPlan(state);
  assert.equal(plan.phase,phase);
  assert.ok(!state.attempted.includes(plan.url));
  state.attempted.push(plan.url);
  state.pages.push(screen(state.pages.length+2,plan.url,body));
}
const route=s=>'10 min\n'+s+'\nvia';
test('all distinct walks, then every shortest tie, then both cards once',()=>{
  const s=setup();
  visit(s,route('1 mile'));
  visit(s,route('2 km')+'\n'+route('0,5 km'));
  visit(s,route('500 m'));
  assert.deepEqual(parkingPlan(s).nearest,['2 B','3 C']);
  visit(s,card('Other','Parking garage','20 B'),'parking');
  visit(s,card('Deck','Parking garage','3 C'),'parking');
  s.names['p2.3']='Plug';
  for (const k of ['p2.3','p7.1']) {
    assert.equal(parkingPlan(s).key,k);
    s.opened.push(k);
  }
  assert.equal(parkingPlan(s).phase,'finish');
});
test('missing distance and wrong origin never unlock cards or repeat a request',()=>{
  const s=setup();
  visit(s,route('2 km'));
  s.pages[1].url=s.pages[1].url.replace('Museum','Station');
  visit(s,'');
  visit(s,route('3 km'));
  const plan=parkingPlan(s);
  assert.equal(plan.phase,'incomplete');
  assert.deepEqual(plan.missing,['1 A','2 B']);
  assert.equal(plan.key,undefined);
});
test('keep locality inside destination and ignore links without a valid source',()=>{
  const s=setup();
  s.locality='Town & travelmode=driving';
  const url=new URL(parkingPlan(s).url);
  assert.deepEqual(url.searchParams.getAll('travelmode'),['walking']);
  assert.equal(url.searchParams.get('destination'),'1 A '+s.locality);
  s.pages=[{...source,url:'https://www.google.com.example/maps/search/EV'}];
  assert.equal(parkingPlan(s).phase,'search');
});

test('an early same-address garage and usable link cannot preempt the remaining walks',()=>{
  const s=setup();
  visit(s,route('1 km'));
  visit(s,route('100 m'));
  s.pages.push(screen(5,maps+'search/parking+2+B+City',card('Deck','Parking lot','2 B')));
  s.names['p5.1']='Deck';
  const next=parkingPlan(s);
  assert.equal(next.phase,'routes');
  assert.equal(new URL(next.url).searchParams.get('destination'),'3 C City');
  assert.equal(next.key,undefined);
});

test('do not promote a near miss in street number or an unmatched card name',()=>{
  const s=setup();
  for (const distance of ['100 m','1 km','2 km']) visit(s,route(distance));
  visit(s,card('Deck','Parking lot','11 A'),'parking');
  assert.deepEqual(parkingPlan(s).matches,[]);
  s.pages.at(-1).body=card('Deck','Parking lot','1 A');
  s.names['p6.1']='Unrelated garage';
  s.names['p2.1']='Plug';
  s.opened.push('p2.1');
  assert.equal(parkingPlan(s).phase,'lookup');
  assert.equal(parkingPlan(s).key,undefined);
  assert.equal(parkingPlan(s).url,maps+'search/Deck+1+A+City');
  visit(s,'','lookup');
  assert.equal(parkingPlan(s).phase,'finish');
});

test('include addresses loaded later on the original list, ignoring unrelated lists',()=>{
  const s=setup();
  s.pages=[{...source,body:point('1 A')},{...source,page:3,body:point('1 A')+'\n'+point('2 B')},
    {...source,page:4,url:maps+'search/elsewhere',body:point('Other')}];
  assert.deepEqual(parkingPlan(s).addresses,['1 A','2 B']);
});
test('empty facility results remain unverified even after an attempted search',()=>{
  const s=setup();
  for (const d of ['1 km','500 m','500 m']) visit(s,route(d));
  visit(s,'','parking');
  visit(s,card('Deck','Parking garage','3 C'),'parking');
  assert.deepEqual(parkingPlan(s).unverified,['2 B']);
});

test('resolve an ambiguous landmark before anchoring the list and walking routes',()=>{
  const page=screen(2,maps+'search/Museum',card('Museum of Art','Museum','1 Station St'));
  assert.equal(parkingSearch(page,'Museum','City'),null);
  assert.equal(parkingSearch(page,'Museum of Art','City\nOther'),null);
  const plan=parkingSearch(page,'Museum of Art','City');
  assert.equal(plan.origin,'Museum of Art City');
  assert.equal(plan.url,maps+'search/EV+charging+parking+near+Museum+of+Art+City');
});

test('recover a missing link from the exact lookup, never from the neighbouring branch',()=>{
  const s=setup();
  for (const d of ['100 m','500 m','1 km']) visit(s,route(d));
  visit(s,card('Deck','Parking garage','1 A'),'parking');
  visit(s,point('11 A')+'\n'+point('1 A'),'lookup');
  s.names={'p7.1':'Plug','p7.2':'Plug','p6.1':'Deck'};
  assert.equal(parkingPlan(s).key,'p7.2');
  s.opened.push('p7.2');
  assert.equal(parkingPlan(s).key,'p6.1');
});

test('a complete component of a compound address allows checking both cards only',()=>{
  const s=setup();
  const address='12 Main Rd NW &, 45 Side St NW';
  s.pages=[{...source,body:point(address)}];
  s.names={'p2.1':'Plug','p4.1':'Deck'};
  visit(s,route('300 m'));
  visit(s,card('Deck','Parking garage','45 Side St NW'),'parking');
  assert.equal(parkingPlan(s).key,'p2.1');
  s.opened.push('p2.1');
  assert.equal(parkingPlan(s).key,'p4.1');
  assert.deepEqual(parkingPlan(s).matches,[]);
  assert.equal(parkingPlan(s).candidates[0].stationAddress,address);
  for(const other of ['145 Side St NW','45 Side St NE','45 Side St','Side St NW']) {
    s.pages.at(-1).body=card('Deck','Parking garage',other);
    assert.equal(parkingPlan(s).phase,'finish');
  }
});

test('compare both station searches before named garage checks and exclude unrelated hits',()=>{
  const page=screen(1,maps+'search/Museum',card('City Museum','Museum','1 Park'));
  const {url,...anchor}=parkingSearch(page,'City Museum','Town');
  const s={...setup(),...anchor,pages:[page,screen(2,url,point('1 A'))]};
  assert.equal(parkingPlan(s).url,maps+'search/EV+charging+stations+near+City+Museum+Town');
  visit(s,point('1 A')+'\n'+point('2 B'),'alternate');
  s.pages.push(screen(4,maps+'search/other',point('9 Z')));
  assert.deepEqual(parkingPlan(s).addresses,['1 A','2 B']);
  visit(s,route('500 m'));
  visit(s,route('200 m'));
  visit(s,card('A & B #1','Parking garage','2 B'),'parking');
  assert.equal(parkingPlan(s).url,maps+'search/A+%26+B+%231+2+B+Town+EV+charging');
  visit(s,point('3 C'),'garageSearch');
  assert.deepEqual(parkingPlan(s).addresses,['1 A','2 B']);
  assert.deepEqual(parkingPlan(s).nearest,['2 B']);
  assert.equal(parkingPlan(s).garageSearches[0].name,'A & B #1');
  assert.equal(parkingPlan(s).garageSearches[0].pages.length,1);
});

test('an empty alternate result is an explicit gap, never an extra vote',()=>{
  const s={...setup(),compare:true};
  s.pages=[screen(2,maps+'search/EV+charging+parking+near+Museum%2C+City',point('1 A'))];
  visit(s,'Loading','alternate');
  assert.deepEqual(parkingPlan(s).searches.map(x=>x.count),[1,0]);
  assert.equal(parkingPlan(s).phase,'routes');
});

test('a compound address prioritizes the primary entrance without inferring access',()=>{
  const s={...setup(),compare:true};
  const address='101 A St &, 20 B St';
  s.pages=[screen(2,maps+'search/EV+charging+parking+near+Museum%2C+City',point(address))];
  visit(s,point(address),'alternate');
  visit(s,route('150 m'));
  visit(s,[card('Other','Parking lot','101 A Street'),
    card('Second garage','Parking garage','20 B St'),
    card('Primary garage','Parking garage','101 A St')].join('\n'),'parking');
  const plan=parkingPlan(s);
  assert.equal(plan.phase,'garageSearch');
  assert.equal(plan.garageSearches[0].name,'Primary garage');
  assert.deepEqual(plan.matches,[]);
  assert.deepEqual(plan.garageSearches[0].pages,[]);
});

test('no garage query with an unresolved alternate walk',()=>{
  const s={...setup(),compare:true};
  s.pages=[screen(2,maps+'search/EV+charging+parking+near+Museum%2C+City',point('1 A'))];
  visit(s,point('2 B'),'alternate');
  visit(s,route('150 m'));
  visit(s,'Loading');
  assert.equal(parkingPlan(s).phase,'incomplete');
  assert.deepEqual(parkingPlan(s).missing,['2 B']);
});
