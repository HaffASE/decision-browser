// Optional planner context. Keep these references separate from the original
// observations. Nothing here admits a URL or certifies a result.
import {scanFocus, placeAddressExcerpts} from './research-navigation.mjs';

function unique(params, key) {
  const values = params.getAll(key);
  if (values.length === 1 && values[0].trim()) return values[0];
}

function screenURL(p) {
  if (p?.mode !== 'screen' || !Number.isSafeInteger(p.page) || p.page < 1 ||
      typeof p.body !== 'string' || p.body.length > 64000 ||
      typeof p.url !== 'string' || !URL.canParse(p.url)) return;
  const url = new URL(p.url);
  if (!url.username && !url.password) return url;
}

function starSort(p) {
  const url = screenURL(p);
  if (!url || scanFocus(url.href, '') !== 'Most stars') return false;
  const q = unique(url.searchParams, 'q');
  return unique(url.searchParams, 'type') === 'repositories' && q &&
    p.body.split('\n').includes('[paragraph] repositories Search Results · ' + q + ' — Sort by: Most stars');
}

function walkingRoute(p) {
  const url = screenURL(p);
  if (url?.origin !== 'https://www.google.com' || url.pathname !== '/maps/dir/') return;
  const params = url.searchParams;
  if (unique(params,'api') !== '1' || unique(params,'travelmode') !== 'walking') return;
  const origin = unique(params,'origin');
  const destination = unique(params,'destination');
  if ([...params.keys()].some(key => !['api','origin','destination','travelmode'].includes(key))) return;
  if (![origin,destination].every(s => s && s.length <= 180 && !/[\p{C}\p{Zl}\p{Zp}]/u.test(s))) return;
  const distances = Array.from(p.body.matchAll(/^\d+ min\n(\d+(?:[.,]\d+)? (?:miles?|km|ft|m))\nvia$/gm), m => m[1]);
  if (distances.length) return {page:p.page,origin,destination,distances};
}

export function researchFollowup(home, goal, pages) {
  if (home === 'https://github.com/' && /\bstars?\b/i.test(goal)) {
    return {
      sortPages: pages.filter(starSort).map(p => p.page),
      advice: 'Cite the numbered screen showing Most stars separately from the text list. Match the same search terms on both. In the answer explicitly quote the identical query on both pages, the sort label, first two projects and both star counts, then verify the license. Prefer one simple topic query without redundant qualifiers. If the count is rounded, report that precision.',
    };
  }
  if (home === 'https://huggingface.co/' && /\b(?:an example|any model|one example)\b/i.test(goal)
      && /\blanguages?\b/i.test(goal)) {
    return {advice: 'Choose a model whose card lists all supported languages and satisfies the requested coverage. A single explicit language suffices when no particular coverage is required. Verify fine-tuning and task. If the card merely says multilingual, only lists evaluation datasets or conflicts with the config, inspect another candidate. Do not infer supported languages from the backbone.'};
  }
  if (home === 'https://www.google.com/maps/' && /\b(?:closest|nearest)\b/i.test(goal)) {
    return {
      walks: pages.map(walkingRoute).filter(Boolean),
      advice: 'If a landmark name is already visible in search results use it immediately for the amenity search. Do not spend a second lookup on its own detail page. Use the original amenity list as a checklist. Compare the shortest displayed walk per address with the same landmark and mode. Check every address tied for the shortest walk for the facility itself, using just the facility type and exact street address plus city. If one lookup misses, check the other tied address immediately. Match the exact building number, street and direction. When a suggested card key appears use open_place on it next. Use the remaining lookup to open the corresponding facility card too. Compare floor and building on BOTH detail cards and cite both. Do not spend a round repeating a search. Reserve a final lookup for direct evidence linking the amenity to the facility. After checking ties, open the matching amenity card using open_place if available, selecting the original amenity result by page and position BEFORE any repeat searches. A card key is only a navigation hint, verify address on arrival. Look for Located in, floor, building or complex matching the facility name. Cite the card, original list, all routes and facility. Distinguish shared premises from guaranteed access, availability or exclusive use. State scope and unresolved addresses.',
    };
  }
  return {};
}

// Only expose observed place paths. Opening one still requires normal admission.
export function placeLinks(labels) {
  const paths = new Set();
  for (const label of labels) {
    const match = /^Click .+; path "(\/maps\/place\/[^"?#\\\s\p{C}]{1,900})"$/u.exec(label);
    if (!match) continue;
    const path = match[1];
    if (new URL(path, 'https://www.google.com').pathname === path) paths.add(path);
    if (paths.size === 8) break;
  }
  return [...paths];
}

// A shared street address suggests a card to inspect, never a verified amenity.
export function chargingCardHints(pages, names) {
  const listings = pages.flatMap(p => {
    const url = screenURL(p);
    if (url?.origin !== 'https://www.google.com' || !url.pathname.startsWith('/maps/search/')) return [];
    return placeAddressExcerpts(p.body).map((item, i) => ({...item, key:'p'+p.page+'.'+(i+1)}));
  });
  const parking = new Set(listings.filter(x => /^parking (garage|lot)$/i.test(x.category)).map(x => x.address));
  return listings.filter(x => /^electric vehicle charging station$/i.test(x.category) &&
    parking.has(x.address) && names[x.key] === x.name).map(({key,address}) => ({key,address}));
}
