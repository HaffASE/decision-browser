import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Script } from 'node:vm';
import { setTimeout as delay } from 'node:timers/promises';
import { cases, startFixture } from './action-readiness-fixtures.mjs';

const fixture = id => startFixture({ id, observe: false, now: () => performance.now() });

test('all readiness pages parse and expose exactly their expected HTTP effects', async () => {
  assert.equal(new Set(cases).size, 17);
  for (const id of cases) {
    const f = await fixture(id);
    const get = async path => (await fetch(f.url + path)).text();
    let evidence;
    try {
      const page = await get('');
      new Script(page.match(/<script>(.*)<\/script>/s)[1]);
      if (id.startsWith('G3')) {
        const first = get('get1');
        await delay(50);
        assert.deepEqual(await Promise.all([first, get('get2')]), ['1', '2']);
      } else if (/^G[1245]$/.test(id)) await get('get1');
      else if (id === 'C2') await get('details');
      else if (id === 'N2' || id === 'N3') {
        const controller = new AbortController();
        const { signal } = controller;
        const pending = fetch(f.url + 'get1', { signal });
        if (id === 'N2') await fetch(f.url + 'events', { signal });
        await delay(400);
        controller.abort();
        await assert.rejects(pending, { name: 'AbortError' });
        await delay(50);
      }
    } finally {
      evidence = await f.finish();
    }
    assert(evidence.oracle, id + ' ' + JSON.stringify(evidence));
  }
});

test('additional action-like requests fail the oracle and never export their URL', async () => {
  const f = await fixture('F1');
  await fetch(f.url);
  await fetch(f.url + 'sensitive-test-marker', { method: 'POST' });
  const evidence = await f.finish();
  assert.equal(evidence.oracle, false);
  assert(!JSON.stringify(evidence).includes('sensitive-test-marker'));
});
