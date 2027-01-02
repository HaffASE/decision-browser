// Optional hints for a research client. No navigation, URL rewriting or
// authorization here. In particular, a requested sort is never an observation.
const github = [
  'For repository searches use /search?q=...&type=repositories. Use topic:<hyphenated-domain> with language:, stars: and created: as applicable. Encode # as %23 and > as %3E. Prefer a precise topic to prose when the topic exists.',
  'For the newest or latest repository use creation unless the task asks about updates. Use text on the same query ending with created:>=YYYY-MM-DD. Start about 90 days back. Read the displayed filters AND count. If zero, go earlier. If multiple, move forward. Bisect the dates until exactly one qualifies from that date through today or document a tie over one day. Verify the result on its own page. Cite the cutoff and count. The cutoff is only a lower bound on creation. Ignore Updated for this question.',
  'For most stars or most recently UPDATED use hybrid with &s=stars&o=desc or &s=updated&o=desc.',
  'Verify the sort label. Compare star counts for a stars ranking. Only for an update ranking, compare all displayed update times. If the first item and the freshest timestamp disagree, inspect both repositories and refine the update query with pushed:. Report the conflict and distinguish the two results. State visible ties and precision. Verify features, license and language on the repository itself.',
  'For personal pricing use hybrid on the product plans page. Cite the selected audience tab and plan cards. If the name is ambiguous, explicitly list ALL personal tiers with monthly prices, 12-month equivalents and distinguishing features. Highlight the entry paid option. Separate calculated totals from advertised annual rates. Do not assume a rename, annual discount or features from a conflicting comparison table.',
].join(' ');

const hub = [
  'For rankings use hybrid on /models?pipeline_tag=<task>&sort=modified (Recently updated) or sort=downloads (Most downloads). Cite the displayed sort, task, leading IDs, dates or counts. Check individual cards. Disclose ties, empty cards, or unsupported architecture claims.',
  'For the latest suitable model inspect cards in displayed order. Check language backbone, training and use. Distinguish a file placeholder, router, or non-language classifier from verified models. A task label does not establish architecture. When the card is unclear, inspect /<owner>/<model>/blob/main/config.json and the file tree. If they conflict, report the declared architecture and concrete shipped configuration separately. Include the next fully documented candidate with architecture and intended use. Explain every skipped entry.',
  'A pre-trained language backbone fine-tuned for a task is distinct from a base-only model. Name the distinction. Unless base-only is required, start with the task ranking. For base-only use &base_model_relation=base (Base only) and verify Active filters or the Model Tree reset state. A checkbox label alone is inconclusive.',
  'For linked Spaces inspect the exact model card. If still unclear use text on the public /api/models/<owner>/<repo>?expand=spaces page on this site. Match its id to the ranking. Only an explicit spaces array establishes what the Hub lists. A missing field is inconclusive. Check any linked IDs. Do not transfer associations from a parent, conversion or text search.',
].join(' ');

const maps = [
  'Use scan. For local lists first resolve a bare ZIP at /maps/search/<ZIP>. Use the resulting town, state AND ZIP in every category query. Read names, addresses, categories, descriptions and paired star ratings together.',
  'For a list of places serving a fast food item, start with /maps/search/fast+food+<dish>+restaurants+near+<town>+<state>+<ZIP> and then /maps/search/<dish>+chains+near+<town>+<state>+<ZIP>. Use a singular dish name. Also try specialty restaurants or a service style like drive thru. A generic dish search can include unrelated restaurants.',
  'Keep verified items from each list. A matching business category or explicit description together with a rating on that listing suffices. Only four rating icons can appear per scan. For a missing rating look up that exact place by name, street, town and state. If the lookup returns a different branch, retain the original address and its own rating. Never infer the menu from the query. Sort the selected places without claiming a global ranking.',
  'For nearest facilities, first resolve the landmark including its city and state which exact location you chose. Search the amenity and facility together near that landmark. Keep all distinct addresses in this original local list, including the last card. Do not take the first two as a ranking.',
  'Measure the walk to every candidate on that list via /maps/dir/?api=1&origin=<landmark and city>&destination=<street and city>&travelmode=walking. Keep the origin and mode fixed. Use the shortest route displayed to each. Verify the facility at the closest address first, then check other close options via /maps/search/<facility type>+<exact street address>+<city> without "near". A charger alone does not establish parking. Cite all distances, same-address evidence, ties and limitations, including any missing closer candidates. Do not assume access rules or availability.',
].join(' ');

function publicSite(url) {
  if (typeof url !== 'string' || !URL.canParse(url)) return;
  const target = new URL(url);
  if (target.protocol !== 'https:' || target.port || target.username || target.password) return;
  return target;
}

function creationQuery(site) {
  if (site?.hostname !== 'github.com' || site.pathname !== '/search') return;
  const params = site.searchParams;
  if (params.getAll('type').join() !== 'repositories' || params.getAll('q').length !== 1) return;
  const q = params.get('q');
  if (/^.{1,512} created:>=\d{4}-\d\d-\d\d$/.test(q)) return q;
}

export function siteNavigation(url) {
  const site = publicSite(url);
  if (site?.hostname === 'github.com') return github;
  if (site?.hostname === 'huggingface.co') return hub;
  if (site?.hostname === 'www.google.com' && /^\/maps(?:\/|$)/.test(site.pathname)) return maps;
  return '';
}

// Suggest a focused literal for a *scan* paired with a rendered listing.
// A broad match here can fill all six slots before the first rating icon.
// Callers can still choose other literals on subsequent detail visits.
export function scanFocus(url, goal) {
  const site = publicSite(url);
  if (!site) return;
  const { hostname, pathname, searchParams } = site;
  if (hostname === 'www.google.com' && pathname === '/maps/dir/'
      && searchParams.getAll('travelmode').join() === 'walking'
      && /\b(?:closest|nearest|distance|within)\b/i.test(goal)) return 'mile | km';
  if (hostname === 'www.google.com' && /^\/maps\/(?:search|place)\//.test(pathname)
      && /\b(?:rat(?:ed|ings?)|stars?)\b/i.test(goal)) return 'stars';
  if (hostname === 'github.com') {
    if (pathname === '/search' && searchParams.get('type') === 'repositories') {
      if (!searchParams.has('s') && !searchParams.has('o') && creationQuery(site)
          && /\b(?:latest|newest)\b/i.test(goal)) return 'Repositories ( | created:>=';
      if (searchParams.getAll('o').some(order => order !== 'desc')
          || searchParams.getAll('s').length !== 1) return;
      if (searchParams.get('s') === 'updated') return 'Recently updated';
      if (searchParams.get('s') === 'stars') return 'Most stars';
    }
    if (/^\/features\/[^/]+\/plans\/?$/.test(pathname) && /\b(?:individuals?|personal)\b/i.test(goal))
      return 'For individuals';
  }
  if (hostname === 'huggingface.co' && pathname === '/models') {
    if (searchParams.get('sort') === 'modified') return 'Recently updated';
    if (searchParams.get('sort') === 'downloads') return 'Most downloads';
  }
}

function creationSearch(p) {
  if (p?.mode === 'screen') {
    const q = creationQuery(publicSite(p.url));
    const matches = p.find?.matches;
    if (!q || !Array.isArray(matches) || !matches.length) return;
    if (matches.length > 6 || matches.some(m => typeof m?.text !== 'string' || m.text.length > 2048)) return null;
    const title = 'repositories Search Results · ' + q;
    const headings = matches.filter(m => m.kind === 'heading' && m.text.startsWith('repositories Search Results · '));
    const counts = matches.filter(m => m.kind === 'item' && /^Repositories \(\d{1,9}\)results$/.test(m.text));
    if (counts.length !== 1 || headings.length !== 1 || headings[0].text !== title) return null;
    const n = Number(counts[0].text.match(/\d+/)[0]);
    for (const {text} of matches) {
      const label = text.startsWith(title + ' — ') ? text.slice(title.length + 3) : text;
      const total = /^(\d+) results?(?: \(\d+ ms\))?$/.exec(label) ?? /^Repositories \((\d+)\)$/.exec(label);
      if (total && Number(total[1]) !== n) return null;
    }
    return [q, n];
  }
  if (p?.mode !== 'text' || p.url !== 'https://github.com/search') return;
  if (typeof p.body !== 'string' || p.body.length > 64000) return null;
  if (!/created:/i.test(p.body)) return;
  const headers = p.body.split('repositories Search Results · ');
  if (headers.length !== 2) return null;
  const header = headers[1].split('\nAdvanced search\n');
  if (header.length !== 2 || header[0].includes('[…]')) return null;
  const title = /^(.{1,560})\nFilter by\n/.exec(header[0]);
  const count = /\nRepositories \((\d{1,9})\)results(?:\n|$)/.exec(header[0]);
  const total = /^(\d{1,9}) results? +\(\d+ ms\)\n\1 results?\n/.exec(header[1]);
  if (!title || !count || !total || count[1] !== total[1]) return null;
  return [title[1], Number(count[1])];
}

// The count from a narrower creation range cannot exceed the wider count.
// Only suggest another cutoff. The caller still needs the original pages
// to verify the repository, the filters and any tie.
export function nextCreationDate(pages, asOf) {
  const day = 86400000;
  const iso = n => new Date(n * day).toISOString().slice(0, 10);
  function date(s) {
    if (typeof s !== 'string' || !/^\d{4}-\d\d-\d\d$/.test(s)) return;
    const n = Date.parse(s) / day;
    if (Number.isInteger(n) && iso(n) === s) return n;
  }
  const today = date(asOf);
  if (today === undefined || !Array.isArray(pages) || pages.length > 100) return;
  let filters;
  const counts = new Map();
  for (const p of pages) {
    const search = creationSearch(p);
    if (search === undefined) continue;
    if (search === null) return;
    const [title, n] = search;
    const query = /^(.{1,512}) created:>=(\d{4}-\d\d-\d\d)$/.exec(title);
    if (!query || /created:/i.test(query[1])) return;
    const since = date(query[2]);
    if (since === undefined || since > today || filters && filters !== query[1]) return;
    if (n === 1 || counts.has(since) && counts.get(since) !== n) return;
    filters = query[1];
    counts.set(since, n);
  }
  if (!counts.size) return;
  let left;
  let right = today + 1;
  let previous = Infinity;
  for (const [since, n] of [...counts].sort(([a], [b]) => a - b)) {
    if (n > previous) return;
    previous = n;
    if (n) left = since;
    else right = Math.min(right, since);
  }
  const next = left === undefined ? right - (today + 1 - right) : Math.floor((left + right) / 2);
  if (next >= 0 && next !== left) return iso(next);
}

// Index verbatim fragments from one admitted screen. Keep the source page
// number with them. Never join different visits by a chain's name alone.
export function ratedPlaceExcerpts({ text, find }, { includeUnmatched = false } = {}) {
  if (typeof text !== 'string' || text.length > 64000 || !Array.isArray(find?.matches)
      || find.matches.length > 6) return [];
  const lines = text.split('\n');
  const ratings = new Map();
  for (const item of find.matches) {
    if (item?.kind !== 'item' || typeof item.text !== 'string') continue;
    const match = /^(.{1,96}) — (?:[0-4](?:\.\d)?|5(?:\.0)?) stars?$/u.exec(item.text);
    if (!match) continue;
    const name = match[1];
    ratings.set(name, ratings.has(name) ? null : item.text);
  }
  const counts = new Map();
  for (const line of lines) counts.set(line, (counts.get(line) ?? 0) + 1);
  const entries = [];
  for (const {name, excerpt, noReviews} of listingCards(lines)) {
    if (counts.get(name) !== 2 || noReviews) continue;
    const rating = ratings.get(name);
    if (rating === null || (!includeUnmatched && !rating)) continue;
    entries.push({ rating: rating ?? null, excerpt });
    if (entries.length === 12) break;
  }
  return entries;
}

// A name can recur at different addresses. Preserve the source excerpt
// of each location without inferring a rating or merging related services.
export function placeAddressExcerpts(text) {
  if (typeof text !== 'string' || text.length > 64000) return [];
  const entries = [];
  for (const {name, category, address, excerpt} of listingCards(text.split('\n'))) {
    entries.push({ name, category, address, excerpt });
    if (entries.length === 12) break;
  }
  return entries;
}

function* listingCards(lines) {
  for (let i = 0; i < lines.length; i++) {
    // A Maps list presents a link and a title followed by the category
    // and road number. Omit uncertain layouts.
    const name = lines[i];
    if (!name.trim() || name.length > 96 || lines[i+1] !== name
        || lines[i-1] === name || lines[i+2] === name) continue;
    const noReviews = lines[i+2] === 'No reviews';
    const pos = noReviews ? i + 3 : i + 2;
    const category = lines[pos];
    if (!category || category.length > 100 || !/\p{L}/u.test(category)) continue;
    const address = pos + (/^\p{Co}$/u.test(lines[pos+1] ?? '') ? 2 : 1);
    if (!/^\d[\dA-Za-z-]* .{1,120}$/u.test(lines[address] ?? '')
        || lines[address] === lines[address+1] || lines[address] === category) continue;
    let end = address + 1;
    const hours = /^(?:Open|Closed|Opens|Closes)\b/;
    if (lines[end] && !hours.test(lines[end]) && hours.test(lines[end+1] ?? '')
        && lines[end].length <= 140) end++;
    const excerpt = lines.slice(i, end).join('\n');
    if (!excerpt.includes('[…]')) yield { name, category, address: lines[address], excerpt, noReviews };
  }
}
