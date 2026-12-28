// Local paired benchmark. Only the generated fixture and a local provider are reachable.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { buildPlan, limits, startFixture } from './action-batches-fixtures.mjs';
import { checkArm, finalize } from './verify-action-batches-ab.mjs';

const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const digest = path => hash(readFileSync(path));
const model = 'nimble-latest';
const pollMs = 25;

export function decide(task, payload, doneBefore) {
  const choices = Object.entries(payload.questions.action.criteria);
  assert(choices.length >= 1 && choices.length <= 26, 'invalid local choice count');
  assert(choices.every(([key])=>/^c(0|[1-9][0-9]?)$/.test(key) && Number(key.slice(1)) < choices.length),
    'invalid local choice key');
  const labels = choices.map(([,s])=>s);
  const has = prefix => labels.some(label=>label.startsWith(prefix));
  let order;
  if (payload.state.page.page.text.includes('Review required')) order = ['UNABLE'];
  else if (task.goal.startsWith('Save a rail itinerary')) {
    order = ['Click "Find trains"', 'Submit "Find trains"', 'Click "Express 09:20"',
      'Select "Window"', 'Check "Quiet coach"', 'Submit "Apply preferences"', 'Click "Apply preferences"',
      'Select "Platform 4"', 'Submit "Add platform"', 'Click "Add platform"', 'Submit "Save itinerary"', 'Click "Save itinerary"'];
  } else if (task.goal.startsWith('Find Lisbon stays')) {
    order = ['Click "Casa Flora"', 'Click "Find stays"'];
  } else if (task.goal.startsWith('Complete the local profile')) {
    order = ['Fill "Full name"', 'Fill "Email"', 'Select "Express"', ...(doneBefore?[]:['DONE']),
      'Submit "Confirm profile"', 'Click "Confirm profile"'];
  } else if (task.goal.startsWith('Set filters: ')) {
    order = ['Batch ', ...task.goal.slice(13).split(', ').map(entry=>{
      const [key,target] = entry.split('=');
      return target==='on' ? 'Check "' + key + '"' : 'Select "' + target + '" for "' + key + '"';
    })];
  } else if (task.goal.startsWith('Increase')) order = ['Click "Increase"','Submit "Increase"'];
  else order = [...(task.goal.startsWith('Fill only')?[]:['Batch ']), ...Object.keys(task.values).map(k=>'Fill "'+k+'"'),
    'Submit "Save"', 'Click "Save"'];
  const prefix = order.find(has);
  assert(prefix, 'adapter found no matching choice');
  const position = labels.findIndex(s=>s.startsWith(prefix));
  if (prefix==='Batch ') {
    const steps=order.filter(s=>/^(Fill|Check|Select) /.test(s) && has(s)).slice(0,5);
    assert(steps.length>=2);
    assert.equal(labels[position], 'Batch '+steps.length+' without submitting: '+steps.join('; '));
  }
  const key = choices[position][0];
  const index = Number(key.slice(1));
  // The existing menu names some native submits "Click" when no caption is added.
  const code = prefix.startsWith('Click ') && !['Click "Express 09:20"','Click "Casa Flora"','Click "Find stays"'].includes(prefix)
    ? 'submit' : prefix.split(' ')[0].toLowerCase();
  const probabilities = Object.fromEntries(choices.map(([id])=>[id,Number(id===key)]));
  return {code,index,offered:has('Batch '),response:{model,usage:{input_tokens:1,output_tokens:1},
    answers:{action:{type:'choice',choice:key,confidence:1,probabilities}}}};
}

export async function provider(task, delayMs, row, record, port) {
  let done = false;
  const server = createServer(async (req,res)=>{
    const start = performance.now();
    row.calls++;
    try {
      assert(req.method==='POST' && req.url==='/v1/systemone' && !req.headers.authorization);
      let raw='';
      req.setEncoding('utf8');
      for await (const chunk of req) {raw+=chunk;assert(raw.length<=1_000_000);}
      const answer=decide(task,JSON.parse(raw),done);
      record('decision',answer.code,answer.index);
      row.offered+=Number(answer.offered);
      row.selected+=Number(answer.code==='batch');
      done ||= answer.code==='done';
      if (delayMs) await sleep(delayMs);
      const body = JSON.stringify(answer.response);
      res.writeHead(200,{'content-type':'application/json','content-length':Buffer.byteLength(body)});
      res.end(body);
    } catch {
      row.valid=false;
      record('decision','invalid',null);
      res.writeHead(400).end();
    } finally {row.providerMs+=performance.now()-start;}
  });
  server.listen(port,'127.0.0.1');
  await once(server,'listening');
  return {port:server.address().port,close:()=>new Promise(resolve=>server.close(resolve))};
}

export async function cancelActiveTask(tool, run_id, record) {
  assert(typeof run_id==='string' && run_id.length>0);
  const reply=tool('cancel_task',{run_id});
  record('rpc','cancel_task',null);
  const {result}=await reply;
  assert(result.run_id===run_id && result.terminal==='running' && result.reason==='cancelled' &&
    result.timings && !Object.hasOwn(result.timings,'total'),'cancellation did not reach an active task');
  record('rpc','cancel_ack',null);
}

async function runTask({binary,chrome}, fixture, endpoint, row, dir, record) {
  const {task}=fixture;
  const start = performance.now();
  const proc = spawn(binary,['serve','--admission','task_scope'],{stdio:['pipe','pipe','ignore'],env:{
    TMPDIR:dir,DECISION_BROWSER_PROVIDER:'local',DECISION_BROWSER_MODEL:model,
    DECISION_BROWSER_CHROME:chrome,DECISION_BROWSER_ENDPOINT:endpoint,
    DECISION_BROWSER_ACTION_BATCHES:row.mode,
  }});
  const closed=once(proc,'close');
  proc.stdin.on('error',()=>{row.valid=false;});
  const timeout=setTimeout(()=>proc.kill(),(task.limits.max_seconds+15)*1000);
  const lines=createInterface({input:proc.stdout})[Symbol.asyncIterator]();
  let counter=0;
  const send=msg=>proc.stdin.write(JSON.stringify({jsonrpc:'2.0',...msg})+'\n');
  const call=async(method,params,scope)=>{
    const id=++counter;
    send({id,method,params});
    let reply=JSON.parse((await lines.next()).value);
    if (reply.method==='elicitation/create') {
      assert(scope && reply.params.message.includes(scope.digest));
      row.forms++;
      send({id:reply.id,result:{action:'accept',content:{reviewed:true}}});
      reply=JSON.parse((await lines.next()).value);
    }
    assert(reply.id===id && reply.result && !reply.result.isError,'MCP failure');
    return reply.result.structuredContent;
  };
  const tool=(name,args,scope)=>call('tools/call',{name,arguments:args},scope);
  try {
    await call('initialize',{protocolVersion:'2025-11-25',capabilities:{elicitation:{form:{}}},
      clientInfo:{name:'action-batches-ab',version:'1'}});
    send({method:'notifications/initialized'});
    const began=performance.now();
    let state=await tool('start_task',{request:task});
    const {run_id}=state.result;
    let acknowledged=false;
    const cancelSignal=fixture.cancelSignal.then(()=>true);
    while (!Number.isFinite(state.result.timings?.total) ||
      ['queued','running','awaiting_human_admission'].includes(state.result.terminal)) {
      assert.equal(state.result.run_id,run_id);
      const scope=state.pending_proposal;
      if (scope) {
        assert(scope.classification==='unresolved' && scope.kind==='beta' &&
          ['C3','C4'].includes(row.case) && scope.run_id===run_id);
        await tool('present_admission',{run_id,proposal_id:scope.proposal_id,digest:scope.digest},scope);
      }
      if (row.case==='D3' && !acknowledged) {
        if (await Promise.race([cancelSignal,sleep(pollMs,false)])) {
          await cancelActiveTask(tool,run_id,record);
          acknowledged=true;
          fixture.releaseCancel();
        }
      } else await sleep(pollMs);
      state=await tool('get_task',{run_id});
    }
    if (row.case==='D3') {
      assert(acknowledged,'missing active cancellation');
      record('rpc','terminal_snapshot',null);
    }
    row.elapsedMs=performance.now()-began;
    const {result}=state;
    assert.equal(result.run_id,run_id);
    Object.assign(row,{terminal:result.terminal,reason:result.reason,usageCalls:result.usage.calls,
      steps:result.usage.steps,input_bytes:result.usage.input_bytes,output_bytes:result.usage.output_bytes});
    const evidence=result.evidence.flatMap(record=>record.startsWith('evidence_records:v1=') ?
      JSON.parse(record.slice('evidence_records:v1='.length)) : [record]);
    if (result.terminal !== 'verified') {
      // Only the runner's fixed diagnostic vocabulary belongs in the log.
      for (const line of evidence) {
        if (/^browser:stage=[a-z_]+ code=[a-z_]+$/.test(line)) console.error(row.id, line);
      }
    }
    const found=evidence.find(s=>s.startsWith('batches:'));
    if (found) {
      const match=/^batches:offered=(\d+) selected=(\d+) planned=(\d+) confirmed=(\d+) stopped=(\d+)$/.exec(found);
      assert(match && Number(match[1])===row.offered && Number(match[2])===row.selected);
      [row.planned,row.confirmed,row.stopped]=match.slice(3).map(Number);
    } else assert(!row.offered);
    if (result.artifact_ids.length) {
      assert.equal(result.artifact_ids.length,1);
      const then=performance.now();
      const data=await tool('read_artifact',{run_id,artifact_id:result.artifact_ids[0],channel:'structured',offset:0,limit:128});
      row.artifactMs=performance.now()-then;
      const bytes=Buffer.from(data.content,'base64');
      assert.equal(hash(bytes),data.sha256);
      assert.deepEqual(JSON.parse(bytes),{checks_passed:task.checks.length});
      row.artifact=true;
    }
  } finally {
    fixture.releaseCancel();
    proc.stdin.end();
    const [exit]=await closed;
    clearTimeout(timeout);
    row.totalMs=performance.now()-start;
    row.cleanup=exit===0 && row.reason!=='cleanup_unknown';
  }
}

export async function attempt(config, pair, arm, id, ports, append) {
  const keys={id,pair_id:pair.pair_id,arm,mode:arm==='A'?pair.a:pair.b,case:pair.case};
  append('starts',{...keys,started_at:new Date().toISOString()});
  const row={...keys,elapsedMs:null,totalMs:null,artifactMs:null,providerMs:0,calls:0,steps:null,
    input_bytes:null,output_bytes:null,usageCalls:null,forms:0,terminal:null,reason:null,
    cleanup:false,artifact:false,oracle:false,offered:0,selected:0,planned:0,confirmed:0,stopped:0,valid:true};
  const dir=mkdtempSync(join(tmpdir(),'batch-'));
  const start=performance.now();
  let seq=0,fixture,stub;
  const record=(kind,code,index)=>append('events',{id,seq:++seq,kind,code,index,ms:performance.now()-start});
  try {
    fixture=await startFixture(pair.case,code=>record('effect',code,null),ports.fixture);
    ports.fixture=fixture.port;
    stub=await provider(fixture.task,pair.delayMs,row,record,ports.stub??0);
    ports.stub=stub.port;
    await runTask(config,fixture,'http://127.0.0.1:'+stub.port+'/v1/systemone',row,dir,record);
  } catch (error) {
    row.valid=false;
    console.error('Failed',id,pair.case,error.name,error.stack?.match(/action-batches-ab.mjs:\d+/)?.[0]);
  } finally {
    await stub?.close();
    await sleep(500);
    row.oracle=await fixture?.finish() ?? false;
    append('attempts',row);
    rmSync(dir,{recursive:true,force:true});
  }
  return row;
}

export async function runPlan(config, plan, append, runAttempt=attempt) {
  let id=0;
  for (const pair of plan) {
    const ports={};
    for (const arm of pair.order) {
      const events=[];
      const row=await runAttempt(config,pair,arm,++id,ports,(name,entry)=>{
        append(name,entry);
        if (name==='events') events.push(entry);
      });
      // Validate after timing and journaling. Assertion diffs can include event codes.
      try {
        checkArm(pair,row,events);
      } catch {
        throw new Error('invalid arm '+id+' ('+pair.case+'/'+arm+'), stopping before next input');
      }
      console.log(id,row.case,row.mode,row.terminal,row.calls,Math.round(row.elapsedMs));
    }
  }
}

async function main() {
  const options=Object.fromEntries(['binary','phase','seed','out','archive-revision'].map(key=>[key,{type:'string'}]));
  const {values:args}=parseArgs({options});
  const config={binary:realpathSync(args.binary),chrome:realpathSync(process.env.DECISION_BROWSER_CHROME)};
  const seed=Number(args.seed??27122026);
  assert(Number.isSafeInteger(seed) && seed>=0 && seed<=0xffffffff);
  const git=(...args)=>execFileSync('git',args,{cwd:new URL('..',import.meta.url),encoding:'utf8'}).trim();
  const archive=args['archive-revision'];
  if (archive !== undefined) {
    assert.match(archive,/^[a-f0-9]{40}$/);
    assert(!existsSync(new URL('../.git',import.meta.url)), 'archive mode requires an exported tree');
  }
  const manifest={phase:args.phase,seed,platform:process.platform,arch:process.arch,
    chrome:execFileSync(config.chrome,['--version'],{encoding:'utf8'}).match(/\d+(?:\.\d+){2,3}/)?.[0],
    node:process.version,revision:archive ?? git('rev-parse','HEAD'),dirty:!!archive || !!git('status','--porcelain'),
    model,policy:'task_scope',limits,pollMs,run_id:randomUUID(),
    sha256:{binary:digest(config.binary),chrome:digest(config.chrome),driver:digest(new URL(import.meta.url)),
      fixtures:digest(new URL('./action-batches-fixtures.mjs',import.meta.url)),
      verifier:digest(new URL('./verify-action-batches-ab.mjs',import.meta.url)),
      cases:digest(new URL('../fixtures/cases.json',import.meta.url)),
      workflows:digest(new URL('../fixtures/workflows.html',import.meta.url))},
    plan:buildPlan(args.phase,seed)};
  mkdirSync(args.out);
  writeFileSync(join(args.out,'manifest.json'),JSON.stringify(manifest,null,2)+'\n');
  const append=(name,row)=>appendFileSync(join(args.out,name+'.jsonl'),JSON.stringify(row)+'\n');
  await runPlan(config,manifest.plan,append);
  if (!(await finalize(args.out)).passed) process.exitCode=1;
}

if (process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) await main();
