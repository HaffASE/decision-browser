import test from 'node:test';
import assert from 'node:assert/strict';
import { researchFollowup, placeLinks, chargingCardHints } from './research-followup.mjs';

const gh = 'https://github.com/';
const url = gh + 'search?type=repositories&q=topic%3Atools&s=stars&o=desc';
const body = '[paragraph] repositories Search Results · topic:tools — Sort by: Most stars';
const scan = {page:2, mode:'screen',url,body};
const list = {page:3, mode:'text',url:gh+'search',body:'repositories Search Results · topic:tools\nFilter by\nA/B'};
const ranked = pages => researchFollowup(gh,'Most popular by stars',pages).sortPages;

test('record visible star sort independently of the extracted list', () => {
  assert.deepEqual(ranked([scan,list]),[2]);
  for (const change of [{body:''},{mode:'text'},{url:url+'&o=asc'},{url:url.replace('github.com','example.org')},
    {url:url.replace('tools','else')},{body:body+' and more'}])
    assert.deepEqual(ranked([{...scan,...change}, list]),[]);
  assert.deepEqual(researchFollowup('https://github.com.example','stars',[scan]),{});
});

test('prefer explicit language coverage only when the task permits choosing a model', () => {
  const hints = goal => researchFollowup('https://huggingface.co/',goal,[]);
  assert.match(hints('Retrieve an example and detail the languages it supports').advice,/another candidate/);
  assert.deepEqual(hints('Latest language model'),{});
});

const maps = 'https://www.google.com/maps/';
const route = {page:3,mode:'screen',url:maps+'dir/?api=1&origin=Museum&destination=12+Pier+Rd&travelmode=walking',
  body:'Options\n10 min\n0.4 mile\nvia\nPier Rd\n12 min\n0.5 mile\nvia\nMain St'};
const walks = pages => researchFollowup(maps,'Closest parking',pages).walks;
test('keep observed walking distances with their own endpoints and page', () => {
  const other={...route,page:4,url:route.url.replace('Museum','Station')};
  assert.deepEqual(walks([route,other]),[
    {page:3,origin:'Museum',destination:'12 Pier Rd',distances:['0.4 mile','0.5 mile']},
    {page:4,origin:'Station',destination:'12 Pier Rd',distances:['0.4 mile','0.5 mile']}]);
  for (const change of [{body:'0.4 mile'}, {body:'10 min\n[…]\n0.4 mile\nvia'}, {mode:'text'},
    {url:route.url.replace('walking','driving')},{url:route.url+'&origin=Two'},
    {url:route.url.replace('www.google.com','maps.example')},{url:route.url+'&travelmode=driving'}])
    assert.deepEqual(walks([{...route,...change}]),[]);
});

test('do not substitute labels for place IDs or pass decoded controls to the planner', () => {
  for (const extra of ['&origin_place_id=x','&destination_place_id=y','&waypoint_place_ids=x',
    '&waypoints=stop','%0Afoo','%E2%80%AE','a'.repeat(256)]) {
    assert.deepEqual(walks([{...route,url:route.url.replace('Museum','Museum'+extra)}]),[]);
  }
});

test('an explicit language requirement takes priority over example selection', () => {
  for (const goal of ['Find an example of a multilingual model supporting at least three languages',
    'Find an example supporting English and German languages']) {
    assert.doesNotMatch(researchFollowup('https://huggingface.co/',goal,[]).advice ?? '',/prefer a monolingual/i);
  }
});

test('only suggest observed Maps place paths, keeping distinct same-name cards', () => {
  const a = '/maps/place/Station/data=!4m7!3m6!1sA';
  const b = a + '2';
  const labels = [a,a,b,'/maps/place/../login','//example.org','/maps/place/x?token=x',
    '/maps/place/x#hash','/maps/place/evil\\path','/maps/place/x/%2e%2e/y','/'].map(path =>
      'Click "Station"; path "' + path + '"');
  assert.deepEqual(placeLinks(labels),[a,b]);
});

test('suggest the same-address charging card without merging same-name sites', () => {
  const search = {mode:'screen',url:maps+'search/nearby'};
  const station = 'Station\nStation\nElectric vehicle charging station\n';
  const first = {...search,page:3,body:station+'2 Elm Rd\nOpen\n'+station+'4 Elm Rd'};
  const second = {...search,page:7,body:'Garage\nGarage\nParking garage\n4 Elm Rd'};
  const names = {'p3.1':'Station','p3.2':'Station'};
  assert.deepEqual(chargingCardHints([first,second],names),[{key:'p3.2',address:'4 Elm Rd'}]);
  assert.deepEqual(chargingCardHints([first,second],{'p3.2':'Other'}),[]);
  assert.deepEqual(chargingCardHints([first,{...second,body:second.body+' NW'}],names),[]);
  assert.deepEqual(chargingCardHints([first,{...second,url:'https://example.org/'}],names),[]);
});
