// Each run has its own provider, fixture, browser and Rust test process.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { setTimeout as sleep } from 'node:timers/promises';
import { provider } from '../../../../scripts/action-batches-ab.mjs';
import { startFixture } from '../../../../scripts/action-batches-fixtures.mjs';

const [, , binary, test, chrome] = process.argv;
for (const name of ['F2','F3','F5','F6','G2','G3','G4']) {
  for (const mode of ['strict','fields','mixed']) {
    const fixture = await startFixture(name, () => {});
    const decisions = [];
    const row = {valid:true,calls:0,offered:0,selected:0,providerMs:0};
    const stub = await provider(fixture.task,0,row,(_,code)=>decisions.push(code),0);
    try {
      const child = spawn(binary, ['--ignored','--exact',test], {
        stdio:['ignore','inherit','inherit'],
        env:{
          TEST_BATCH_CASE:name, TEST_BATCH_MODE:mode, TEST_BATCH_TASK:JSON.stringify(fixture.task),
          DECISION_BROWSER_CHROME:chrome, DECISION_BROWSER_PROVIDER:'local',
          DECISION_BROWSER_MODEL:'nimble-latest',
          DECISION_BROWSER_ENDPOINT:'http://127.0.0.1:'+stub.port+'/v1/systemone',
        },
      });
      const [exit] = await once(child,'close');
      assert.equal(exit,0,name+' '+mode);
      const fields = name.startsWith('F');
      const edits = fields ? Array(Number(name[1])).fill('fill') :
        name==='G2' ? ['check','check'] : ['check','select','select',...(name==='G4'?['check']:[])];
      const grouped = mode==='mixed' || (fields && mode==='fields');
      const expected = grouped ? ['batch', ...edits.slice(5)] : edits;
      if (fields) expected.push('submit');
      assert.deepEqual(decisions,expected);
      assert(row.valid && row.calls===expected.length && row.offered===Number(grouped));
    } finally {
      await stub.close();
      await sleep(500);
      assert(await fixture.finish(),name+' '+mode+' server effects');
    }
  }
}
