// A read-only queue for nearest EV parking. Each proposed scan still goes
// through normal client admission. Use one task's full observation history.
import {placeAddressExcerpts} from './research-navigation.mjs';
import {researchFollowup} from './research-followup.mjs';

const maps = 'https://www.google.com/maps/';
const station = /^electric vehicle charging station$/i;
const facility = /^parking (garage|lot)$/i;
const valid = s => typeof s === 'string' && s.trim() && s.length <= 180 && !/[\p{C}\p{Zl}\p{Zp}]/u.test(s);

function listings(p) {
  if (p.mode !== 'screen' || !Number.isSafeInteger(p.page) || p.page < 1 ||
      !p.url?.startsWith(maps+'search/')) return [];
  return placeAddressExcerpts(p.body).map((item,i) => ({
    ...item, key:'p'+p.page+'.'+(i+1), page:p.page
  }));
}

function metres(distance) {
  const [amount,unit] = distance.split(' ');
  return Number(amount.replace(',','.')) * {mile:1609.344,miles:1609.344,ft:0.3048,m:1,km:1000}[unit];
}

const search = query => maps+'search/'+encodeURIComponent(query).replaceAll('%20','+');

export function parkingPlan({pages, origin, locality, names = {}, attempted = [], opened = [], compare = false}) {
  const source = pages.find(p => listings(p).some(x => station.test(x.category)));
  if (compare && !valid(origin)) return {phase:'incomplete'};
  if (!compare && !source) return {phase:'search'};
  const urls = compare ? [search('EV charging parking near '+origin), search('EV charging stations near '+origin)]
    : [source.url];
  const stations = [];
  const searches = urls.map(url => {
    const screens = pages.filter(p => p.url === url && p.mode === 'screen');
    const results = screens.flatMap(listings).filter(x => station.test(x.category));
    stations.push(...results);
    return {url, pages:screens.map(p => p.page), count:new Set(results.map(x => x.address)).size};
  });
  const addresses = [...new Set(stations.map(x => x.address))];
  const base = {source:stations[0]?.page, addresses};
  if (compare) {
    base.searches = searches;
    if (!attempted.includes(urls[1])) return {...base,phase:'alternate',url:urls[1]};
  }
  if (!addresses.length) return {...base,phase:'incomplete'};
  if (!origin && !locality) return {...base,phase:'origin'};
  if (!valid(origin) || !valid(locality) || !addresses.every(a => valid(a+' '+locality)))
    return {...base,phase:'incomplete'};
  const walks = researchFollowup(maps,'nearest',pages).walks.filter(w => w.origin === origin);
  const routes = [];
  const missing = [];
  for (const address of addresses) {
    const destination = address+' '+locality;
    const url = maps+'dir/?'+new URLSearchParams({api:'1',origin,destination,travelmode:'walking'});
    const walk = walks.find(w => w.destination === destination);
    if (!walk) {
      if (!attempted.includes(url)) return {...base,phase:'routes',routes,missing,url};
      missing.push(address);
      continue;
    }
    const shortest = walk.distances.reduce((a,b) => metres(a) <= metres(b) ? a : b);
    routes.push({address,page:walk.page,shortest});
  }
  if (missing.length) return {...base,phase:'incomplete',routes,missing};
  const minimum = Math.min(...routes.map(r => metres(r.shortest)));
  const nearest = routes.filter(r => Math.abs(metres(r.shortest)-minimum)<1e-6).map(r => r.address);
  const unverified = [];
  const ranked = {...base,routes,nearest,unverified};
  const pairs = [];
  for (const address of nearest) {
    const url = maps+'search/'+encodeURIComponent('parking '+address+' '+locality).replaceAll('%20','+');
    if (!attempted.includes(url)) return {...ranked,phase:'parking',url};
    const candidates = pages.filter(p => p.url === url).flatMap(listings)
      .filter(x => facility.test(x.category));
    if (!candidates.length) unverified.push(address);
    // A second numbered entrance is a lead for inspection, not proof of access.
    const parts = address.split(/\s+&,\s+/);
    const compound = parts.length === 2 && parts.every(p => /^\d[\w-]* .+/.test(p));
    for (const garage of candidates) {
      if (garage.address === address || (compound && parts.includes(garage.address)))
        pairs.push({stationAddress:address, garage});
    }
  }
  const matches = [], candidates = [];
  for (const {stationAddress, garage:g} of pairs) {
    const info = {address:g.address, garage:g.name, page:g.page};
    if (stationAddress === g.address) matches.push(info);
    else candidates.push({...info, stationAddress});
  }
  if (candidates.length) ranked.candidates = candidates;
  if (compare) {
    // Check the first numbered entrance before secondary addresses. A query
    // is only a request for evidence, even when it contains 'EV charging'.
    const priority = p => p.stationAddress.split(/\s+&,\s+/)[0] === p.garage.address ? 0 : 1;
    pairs.sort((a,b) => priority(a)-priority(b));
    ranked.garageSearches = [];
    for (const address of nearest) {
      const garage = pairs.find(p => p.stationAddress === address && valid(p.garage.name))?.garage;
      if (!garage) continue;
      const url = search([garage.name,garage.address,locality,'EV charging'].join(' '));
      const hits = pages.filter(p => p.mode === 'screen' && p.url === url);
      ranked.garageSearches.push({name:garage.name,address:garage.address,source:garage.page,
        url,pages:hits.map(p => p.page)});
      if (!attempted.includes(url)) return {...ranked,matches,phase:'garageSearch',url};
    }
  }
  const checked = new Set();
  for (const {stationAddress, garage} of pairs) {
    const key = JSON.stringify([stationAddress, garage.address]);
    if (checked.has(key)) continue;
    checked.add(key);
    const garages = pairs.filter(p => p.stationAddress === stationAddress).map(p => p.garage);
    for (const [items, address] of [[stations,stationAddress],[garages,garage.address]]) {
      const atAddress = items.filter(x => x.address === address);
      const item = atAddress.find(x => names[x.key] === x.name);
      if (item) {
        if (!opened.includes(item.key)) return {...ranked,matches,phase:'details',key:item.key};
        continue;
      }
      // A title can appear before its link becomes actionable. Use a
      // separate admitted search, never manufacture a place ID or click.
      const name = atAddress[0]?.name;
      if (valid(name)) {
        const query = [name,address,locality].join(' ');
        const url = maps+'search/'+encodeURIComponent(query).replaceAll('%20','+');
        if (!attempted.includes(url)) return {...ranked,matches,phase:'lookup',url};
        const recovered = pages.filter(p => p.url === url).flatMap(listings).find(x =>
          x.address === address && x.name === name && x.category === atAddress[0].category &&
          names[x.key] === name);
        if (recovered && !opened.includes(recovered.key))
          return {...ranked,matches,phase:'details',key:recovered.key};
      }
    }
  }
  return {...ranked,matches,phase:'finish'};
}

// Resolve an ambiguous landmark before constructing either the local list
// or the walking origins. Only accept a name visible in the landmark search.
export function parkingSearch(page, landmark, locality) {
  if (!valid(landmark) || !valid(locality) || !valid(landmark+' '+locality) ||
      !listings(page).some(x => x.name === landmark)) return null;
  const origin = landmark+' '+locality;
  return {origin,locality,compare:true,url:search('EV charging parking near '+origin)};
}
