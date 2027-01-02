import { test } from 'node:test';
import assert from 'node:assert/strict';
import { nextCreationDate, placeAddressExcerpts, ratedPlaceExcerpts, scanFocus, siteNavigation } from './research-navigation.mjs';

test('map ratings leave room for icon matches only on place and search pages', () => {
  const base = 'https://www.google.com/maps/';
  for (const path of ['place/Test', 'search/sushi+in+Oslo'])
    assert.equal(scanFocus(base + path, 'Find two highly rated restaurants.'), 'stars');
  assert.equal(scanFocus(base + 'search/parking', 'Find the closest garage.'), undefined);
  assert.equal(scanFocus(base + 'dir/A/B', 'Compare ratings.'), undefined);
  assert.equal(siteNavigation('https://www.google.com/travel/'), '');
  assert.equal(siteNavigation('https://www.google.com/maps2'), '');
});

test('ranking hints rely on the selected site and route, never on untrusted search text', () => {
  for (const [path, label] of [
    ['github.com/search?type=repositories&s=stars', 'Most stars'],
    ['github.com/search?s=updated&type=repositories', 'Recently updated'],
    ['github.com/features/other/plans', 'For individuals'],
    ['huggingface.co/models?sort=downloads', 'Most downloads'],
    ['huggingface.co/models?sort=modified', 'Recently updated'],
  ]) {
    const url = 'https://' + path + (path.includes('?') ? '&' : '?') + 'q=untrusted';
    assert.equal(scanFocus(url, 'Individual plans'), label);
    assert.doesNotMatch(siteNavigation(url), /untrusted/);
  }
  assert.equal(scanFocus('https://github.com/search?q=stars&type=repositories', 'Most stars'), undefined);
  for (const sort of ['stars', 'updated']) {
    const base = 'https://github.com/search?type=repositories&s=' + sort;
    for (const order of ['asc', 'unknown', 'desc&o=asc'])
      assert.equal(scanFocus(base + '&o=' + order, 'Rank'), undefined);
  }
  assert.equal(scanFocus('https://github.com/features/other/plans', 'Team pricing'), undefined);
  assert.equal(scanFocus('https://huggingface.co/org/repo?sort=modified', 'Newest'), undefined);
});

test('unknown origins and credentials never receive site instructions', () => {
  for (const origin of ['http://github.com', 'https://github.com.example', 'https://name@github.com',
    'https://github.com:8000', 'https://github.com@other.example']) {
    const url = origin + '/search?s=updated&type=repositories';
    assert.equal(siteNavigation(url), '');
    assert.equal(scanFocus(url, 'Rank repositories'), undefined);
  }
});

test('creation searches bisect only explicit counts from equivalent filtered pages', () => {
  const now = '2026-03-12';
  const page = (since, n, filter='topic:music stars:>20') => ({
    url: 'https://github.com/search', mode: 'text',
    body: `repositories Search Results · ${filter} created:>=${since}\n`
      + `Filter by\nCode (...)results\nRepositories (${n})results\nAdvanced search\n`
      + `${n} result${n === 1 ? '' : 's'}  (99 ms)\n${n} result${n === 1 ? '' : 's'}\n`,
  });
  const many = page('2026-03-01', 3);
  const none = page('2026-03-09', 0);
  assert.equal(nextCreationDate([many], now), '2026-03-07');
  assert.equal(nextCreationDate([many, none], now), '2026-03-05');
  assert.equal(nextCreationDate([none], now), '2026-03-05');
  assert.equal(nextCreationDate([many, page('2026-03-05', 1), none], now), undefined);
  assert.equal(nextCreationDate([many, page('2026-03-02', 0)], now), undefined);
  for (const bad of [page('2026-03-09', 0, 'topic:jazz'), page('2026-03-09', 4),
    page('2026-03-01', 0), page('2026-03-14', 2), page('2026-02-29', 0)]) {
    assert.equal(nextCreationDate([many, bad], now), undefined);
  }
  for (const invalid of [{...many, url: 'https://example.org/search'}, {...many, mode: 'screen'},
    {...many, body: many.body.replace('(3)results', '(7)results')},
    {...many, body: many.body.replace('Filter by', '[…]')},
    {...many, body: many.body.repeat(2)}, page('2026-03-04', 4, 'created:<2025-02-01')]) {
    assert.equal(nextCreationDate([invalid], now), undefined);
  }
  const only = page('2026-03-05', 1);
  for (const body of [only.body.replace('Filter by', '[…]'), only.body.repeat(2),
    only.body.replace('Search Results · ', '[…]')]) {
    assert.equal(nextCreationDate([many, {...only, body}, none], now), undefined);
  }
  assert.equal(nextCreationDate([many, {...only, body: 'different search'}, none], now), '2026-03-05');
  assert.equal(nextCreationDate([many], '2026-02-29'), undefined);
  assert.equal(nextCreationDate([], now), undefined);
});

test('walking distance focus applies only to the matching Maps route and proximity goal', () => {
  const url = 'https://www.google.com/maps/dir/?api=1&origin=A&destination=B&travelmode=walking';
  assert.equal(scanFocus(url, 'Find the closest park'), 'mile | km');
  assert.equal(scanFocus(url, 'Compare ratings'), undefined);
  assert.equal(scanFocus(url.replace('walking', 'transit'), 'Find nearest park'), undefined);
  assert.equal(scanFocus(url.replace('/dir/', '/search/'), 'Find nearest park'), undefined);
  assert.equal(scanFocus(url.replace('www.google.com', 'example.com'), 'Find nearest park'), undefined);
});

test('a creation cutoff can come from a rendered GitHub filter and count on the same screen', () => {
  const now = '2026-03-12';
  const screen = (date, count) => {
    const q = 'topic:music stars:>20 created:>=' + date;
    const url = 'https://github.com/search?' + new URLSearchParams({type:'repositories', q});
    return { url, mode: 'screen', find: { matches: [
      {kind:'heading', text:'repositories Search Results · ' + q},
      {kind:'item', text:'Repositories (' + count + ')results'},
    ] } };
  };
  const page = screen('2026-03-01', 4);
  const empty = screen('2026-03-09', 0);
  assert.equal(scanFocus(page.url,'Find the latest repository'), 'Repositories ( | created:>=');
  assert.equal(scanFocus(page.url,'Find the most starred repository'), undefined);
  assert.equal(scanFocus(page.url + '&s=stars','Rank newest by stars'), 'Most stars');
  assert.equal(scanFocus(page.url + '&q=other','Find the latest repository'), undefined);
  assert.equal(nextCreationDate([page, empty], now), '2026-03-05');
  assert.equal(nextCreationDate([page,screen('2026-03-05',1),empty], now), undefined);
  const [title, count] = page.find.matches;
  const peer = {kind:'heading',text:'4 results'};
  const scoped = {kind:'paragraph',text:title.text + ' — 4 results (40 ms)'};
  const tab = {kind:'paragraph',text:title.text + ' — Repositories (4)'};
  const visible = matches => ({ ...page, find: { matches } });
  assert.equal(nextCreationDate([visible([title,count,peer,scoped,tab])], now), '2026-03-07');
  for (const extra of [{...peer,text:'1 result'}, {...scoped,text:title.text + ' — 2 results (23 ms)'},
    {...tab,text:title.text + ' — Repositories (0)'}, {...title,text:title.text + ' topic:other'},
    {kind:'item',text:['Repositories (4)results']}, {kind:'item',text:{toString:42}}, null]) {
    assert.equal(nextCreationDate([visible([title,count,extra])], now), undefined);
  }
  for (const matches of [[count], [title], [title,count,count], [title,{...count,kind:'paragraph'}],
    [{...title, text:title.text + ' other'},count], [title,{...count,text:'1 result'}]]) {
    assert.equal(nextCreationDate([{...page,find:{matches}}], now), undefined);
  }
  for (const url of [page.url.replace('github.com','example.org'), page.url.replace('repositories','issues'),
    page.url + '&q=other','https://github.com/search','invalid']) {
    assert.equal(nextCreationDate([{...page,url}], now), undefined);
  }
});

test('place excerpts retain same-screen evidence for separate branches', () => {
  const matches = [
    { kind: 'item', text: 'Corner Café — 4.3 stars' },
    { kind: 'item', text: 'Pier — 4.2 stars' },
  ];
  const screen = text => ({ text, find: { matches } });
  const listing = 'Corner Café\nCorner Café\nCoffee shop\n\uE934\n12 Cove Rd\nCoffee and pies';
  const next = 'Pier\nPier\nDiner\n17 Reef St';
  assert.deepEqual(ratedPlaceExcerpts(screen(listing + '\nClosed\n' + next + '\nOpen')), [
    { rating: matches[0].text, excerpt: listing },
    { rating: matches[1].text, excerpt: next },
  ]);
  const other = 'Corner Café\nCorner Café\nCafe\n50 North St';
  assert.deepEqual(ratedPlaceExcerpts(screen(other)), [{ rating: matches[0].text, excerpt: other }]);
  assert.deepEqual(ratedPlaceExcerpts(screen(listing + '\n' + other)), []);
  assert.deepEqual(ratedPlaceExcerpts(screen(listing + '\n' + next))[0],
    { rating: matches[0].text, excerpt: listing.slice(0, listing.indexOf('\nCoffee and pies')) });
});

test('only a unique native item match and an unambiguous full entry qualify', () => {
  const item = { kind: 'item', text: 'Pier — 4.2 stars' };
  const text = 'Pier\nPier\nDiner\n17 Reef St';
  for (const matches of [[], [item, item], [{...item, kind: 'paragraph'}],
    [{...item, text: 'Pier — 9 stars'}], [{...item, text: 'Pier Annex — 4 stars'}]]) {
    assert.deepEqual(ratedPlaceExcerpts({text, find:{matches}}), []);
  }
  assert.deepEqual(ratedPlaceExcerpts({text: text + '\n[item] ' + item.text}), []);
  for (const short of ['Pier\nDiner\n17 Reef St', 'Pier\nPier\nDiner\n[…]\n17 Reef St',
    'Pier\nPier\nDiner\n7 Eleven\n7 Eleven\nConvenience store\n18 Reef St',
    'Pier\nPier\nDiner\n\uE934\n7 Eleven\n7 Eleven\nConvenience store\n18 Reef St',
    'Pier\nPier\n7 Eleven\n7 Eleven\nConvenience store\n18 Reef St',
    'Pier\nPier\nDiner\nAnnex\nAnnex\nBar\n18 Reef St', 'Pier\nPier\nDiner']) {
    assert.deepEqual(ratedPlaceExcerpts({text:short, find:{matches:[item]}}), []);
  }
});

test('a visible listing beyond the rating sample is a follow-up, never a scored branch', () => {
  const names = ['Lido', 'Pier', 'Ferry', 'Port', 'Dock'];
  const text = names.map((name, i) => name + '\n' + name + '\nDiner\n' + (i+1) + ' Reef Rd').join('\n');
  const matches = names.slice(0, 4).map(name => ({ kind: 'item', text: name + ' — 4.2 stars' }));
  const screen = { text, find: { matches } };
  const index = ratedPlaceExcerpts(screen, { includeUnmatched: true });
  assert.deepEqual(index.slice(0, 4), ratedPlaceExcerpts(screen));
  assert.deepEqual(index[4], { rating: null, excerpt: 'Dock\nDock\nDiner\n5 Reef Rd' });
  const ambiguous = text + '\nDock\nDock\nDiner\n80 Reef Rd';
  assert.equal(ratedPlaceExcerpts({ ...screen, text: ambiguous }, { includeUnmatched: true }).length, 4);
  const repeated = { text, find: { matches: [...matches, matches[1]] } };
  assert.equal(ratedPlaceExcerpts(repeated, { includeUnmatched: true }).length, 4);
});

test('addresses of same-name branches stay distinct without implying a rating or accessibility', () => {
  const a = 'Q Charge\nQ Charge\nNo reviews\nElectric vehicle charging station\n10 Pier Way';
  const b = 'Q Charge\nQ Charge\nElectric vehicle charging station\n14 Shore Rd';
  const c = 'Park\nPark\nParking garage\n\uE934\n14 Shore Rd';
  const text = [a,'Open 24 hours',b,'Website',c,'Directions'].join('\n');
  assert.deepEqual(placeAddressExcerpts(text), [
    { name:'Q Charge', category:'Electric vehicle charging station', address:'10 Pier Way', excerpt:a },
    { name:'Q Charge', category:'Electric vehicle charging station', address:'14 Shore Rd', excerpt:b },
    { name:'Park', category:'Parking garage', address:'14 Shore Rd', excerpt:c },
  ]);
  const find = {matches:[{kind:'item', text:'Q Charge — 4 stars'}]};
  assert.deepEqual(ratedPlaceExcerpts({text,find}), []);
  assert.deepEqual(ratedPlaceExcerpts({text:a,find}), []);
  for (const bad of [null, 'X'.repeat(64001), a.split('\n').slice(0,-1).join('\n'),
    a.replace('No reviews','[…]'), a.replace('10 Pier Way','10 Pier Way\n10 Pier Way'),
    b.replace('14 Shore Rd','14 Cho[…]'), c.replace('Parking garage','[…]')])
    assert.deepEqual(placeAddressExcerpts(bad), []);
  assert.equal(placeAddressExcerpts((b+'\n').repeat(50)).length,12);
});
