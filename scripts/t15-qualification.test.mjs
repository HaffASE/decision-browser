import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawn } from 'node:child_process';
import { chmod, copyFile, mkdtemp, readFile, readdir, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { mergeQualification, runQualification } from './t15-qualification.mjs';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const WRAPPER = join(ROOT, 'scripts/t15-qualification.mjs');
const CONFIGURATION = {
  jev: { model: 'jev-latest', endpoint: 'https://api.typesafe.ai/v1/systemone' },
  luna: { model: 'gpt-6-luna', endpoint: 'https://api.openai.com/v1/decisions' },
  gemini: { model: 'gemini-decision-1', endpoint: 'https://opencode.ai/inference/systemone/v1/systemone' },
};
const HOSTS = {
  linux: { platform: 'linux', architecture: 'x86_64', machine: 'x86_64' },
  macos: { platform: 'macos', architecture: 'aarch64', machine: 'arm64' },
};
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const json = async path => JSON.parse(await readFile(path));

const ORIGINAL_KEYS = Object.fromEntries(['TYPESAFE_API_KEY', 'OPENAI_API_KEY', 'OPENCODE_API_KEY'].map(name => [name, process.env[name]]));
test.before(() => {
  for (const name of Object.keys(ORIGINAL_KEYS)) process.env[name] = `test-only-${name}-unusable-key`;
});
test.after(() => {
  for (const [name, value] of Object.entries(ORIGINAL_KEYS)) {
    if (value === undefined) delete process.env[name]; else process.env[name] = value;
  }
});

// Every run below executes this independent process. It emits protocol records
// and real process exit codes without executing the product or using a network.
const MOCK = String.raw`#!/usr/bin/env node
import { appendFileSync, readFileSync, renameSync, symlinkSync, unlinkSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';
const self = fileURLToPath(import.meta.url);
const config = JSON.parse(readFileSync(self + '.json'));
const [binary, binarySha, route, output, flag] = process.argv.slice(2);
const cases = JSON.parse(readFileSync(config.cases)).cases;
if(binary==='--list'){console.log(JSON.stringify(config.mode==='wrong_inventory'?[]:cases.map(item=>item.name)));process.exit(0);}
if (flag !== '--synthetic-step-forms') process.exit(5);
const hash = data => createHash('sha256').update(data).digest('hex');
const controls = {
 hotel:['Click "Find stays"'], autocomplete:['Click "Zurich Airport (ZRH)"'],
 calendar:['Click "Departure"','Click "September 20, 2026"','Click "Done"'],
 consent:['Click "Reject all"','Click "Find routes"'], delayed_menu:['Click "Sections"'],
 below_fold:['Click "Mark evidence as read"'], article:['Click "Search articles"'],
};
const variants = {click:'native_activation_form',select:'native_sort_form',counter:'native_counter_form',loading_overlay:'auto_loading_service_form'};
appendFileSync(config.invocations, config.platform + '/' + route + '\n');
const routeKeys = ['TYPESAFE_API_KEY','OPENAI_API_KEY','OPENCODE_API_KEY'];
writeFileSync(output + '.env.json', JSON.stringify(routeKeys.filter(name => process.env[name])));
const marker = config.platform + '-' + route;
const header = {type:'manifest',binary,binary_sha256:binarySha,harness_sha256:hash(readFileSync(self)),
 provider:route,cases:cases.map(item=>item.name),max_provider_calls:312,attempts_per_case:1,
 admission_mode:'task_scope',browser_mode:'isolated',synthetic_step_forms:true,
 platform:config.platform,architecture:config.architecture};
const rows = cases.map((spec, i) => {
 const name = spec.name;
 const start = spec.kind==='public' ? spec.start_url : 'http://127.0.0.1:23456/'+name+'/';
 const run = 'run-'+marker+'-'+i;
 const artifact = 'artifact-'+marker+'-'+i;
 const filename = hash(Buffer.from(run+'\0'+artifact))+'.bin';
 const artifactContent = config.mode==='artifact_credential'&&route==='jev'&&i===0
   ? Buffer.from(process.env.TYPESAFE_API_KEY) : Buffer.from(i===0&&Object.hasOwn(config,'checkedArtifact')
     ? config.checkedArtifact : JSON.stringify({checks_passed:spec.checks.length}));
 writeFileSync(process.env.DECISION_BROWSER_MATRIX_ARTIFACT_DIR+'/'+filename,artifactContent,{flag:'wx',mode:0o600});
 const confirmed = !(config.failures?.[route]??[]).includes(name);
 const exchanges = (controls[name]??[]).map((description, j) => {
  const scope={kind:'beta',operation:'click',classification:'unresolved',input_value:null,
   run_id:run,description,url:start,destination_url:start,document_origin:new URL(start).origin,
   destination_origin:new URL(start).origin,proposal_id:'proposal-'+marker+'-'+i+'-'+j,digest:'a'.repeat(64)};
  const form={jsonrpc:'2.0',id:'form-'+i+'-'+j,method:'elicitation/create',params:{
   mode:'form',message:JSON.stringify(scope)}};
  if(config.timestamp && route==='jev' && name==='hotel' && j===0) {
   scope.deadline=config.timestamp.recorded;scope.expires_at=config.timestamp.recorded;
   const displayed={...scope,deadline:config.timestamp.shown,expires_at:config.timestamp.shown};
   if(config.timestamp.asymmetric)displayed.expires_at=scope.expires_at;
   if(config.timestamp.missing)delete displayed.expires_at;
   if(config.timestamp.changedDigest)displayed.digest='b'.repeat(64);
   form.params.message=JSON.stringify(displayed);
  }
  return {scope,form,request:{params:{name:'present_admission',arguments:{
   run_id:run,proposal_id:scope.proposal_id,digest:scope.digest}}},synthetic_reply:{
   jsonrpc:'2.0',id:form.id,result:{action:'accept',content:{reviewed:true}}},
   response:{result:{structuredContent:{result:{run_id:run}}}}};
 });
 const checks=spec.checks.map(check=>{
  const kind={text_equals:'text',value_equals:'value',url_equals:'route'}[check.type];
  return {...(kind==='route'?{}:{target:check.target}),kind,expected:check.value.replaceAll('__BASE_URL__',start)};
 });
 let observed=structuredClone(spec.expected_events??[]);
 let counter=0,details=0;
 switch(name){
 case 'click': observed=[{name:'activate',query:null,order:null}];break;
 case 'select': observed=[{name:'sort',query:null,order:'newest'}];break;
 case 'counter': counter=3;observed=Array.from({length:3},()=>({name:'increment',query:null,order:null}));break;
 case 'search': observed=[{name:'search',query:spec.values['Search query'],order:null}];break;
 case 'navigate':details=1;break;
 }
 if(!confirmed){observed=[];counter=0;details=0;}
 return {type:'case',case:name,provider:route,
  reported_provider:Object.hasOwn(config.reportedProviders??{},route)?config.reportedProviders[route]:{jev:'typesafe',luna:'openai',gemini:'gemini'}[route],
  confirmed,error:null,run_id:run,start_task_calls:1,
  oracle_kind:spec.kind==='public'?'public_url_check':'fixture_server',fixture_variant:variants[name]??null,
  startup_forms:0,step_forms:exchanges.length,synthetic_step_forms_enabled:Boolean(controls[name]),
  synthetic_form_exchanges:exchanges,usage_complete:true,server_exited_cleanly:true,
  request:{goal:spec.goal,start_url:start,mode:'isolated',values:spec.values,checks,
   limits:{max_steps:spec.max_steps,max_provider_calls:spec.max_provider_calls,
    max_seconds:Math.trunc(spec.timeout_s),max_input_bytes:spec.max_input_bytes},privacy:{send_images:false},visual:false},
  oracle:spec.kind==='public'?null:confirmed,
  fixture_observation:spec.kind==='public'?null:{success:confirmed,expected:spec.expected_events??null,observed,counter,details_visits:details},
  artifacts:[{id:artifact,file:filename,bytes:artifactContent.length,sha256:hash(artifactContent)}],
  snapshot:{pending_proposal:null,result:{run_id:run,terminal:confirmed?'verified':'verification_failed',
   functional:confirmed?'verified':'failed',reason:confirmed?null:'verification_failed',
   last_url:confirmed?checks.find(check=>check.kind==='route')?.expected??start:start,
   artifact_ids:[artifact],timings:{total:1},verification:{page_checks:confirmed?'verified':'not_established',external_effect:'unknown'},
   usage:{calls:1,steps:Math.max(1,exchanges.length),input_bytes:100,output_bytes:100,stored_bytes:artifactContent.length}}}};
});
if(route==='jev' && config.lastUrl) {
 const row=rows.find(row=>row.case===config.lastUrl.case);
 row.snapshot.result.last_url=config.lastUrl.missing?null:row.request.start_url+
   (row.request.checks.find(check=>check.kind==='route').expected===row.request.start_url?'unexpected':'');
}
if(config.governedHotel) {
 const row=rows.find(item=>item.case==='hotel');
 row.snapshot.result.usage.calls=0;row.snapshot.result.usage.input_bytes=0;row.snapshot.result.usage.output_bytes=0;
 row.snapshot.result.evidence=['preparation_sequence:find_open_verified_v1'];row.provider_exercised=false;
}
if(route==='jev' && config.observation) {
 const changed=rows.find(row=>row.case===config.observation.case);
 const {case:name,success=false,...observation}=config.observation;
 Object.assign(changed.fixture_observation,observation,{success});
 changed.oracle=success;changed.confirmed=success;
 changed.snapshot.result.terminal=success?'verified':'verification_failed';
 changed.snapshot.result.functional=success?'verified':'failed';
 changed.snapshot.result.reason=success?null:'verification_failed';
 changed.snapshot.result.verification.page_checks=success?'verified':'not_established';
}
if (route==='jev') {
 if(config.governedHotel) {
  const row=rows.find(item=>item.case==='hotel');
  switch(config.mode) {
   case 'zero_other_case': {const other=rows.find(item=>item.case==='article');other.snapshot.result.usage={...row.snapshot.result.usage};other.snapshot.result.evidence=[...row.snapshot.result.evidence];other.provider_exercised=false;break;}
   case 'zero_no_marker':row.snapshot.result.evidence=[];break;
   case 'zero_duplicate_marker':row.snapshot.result.evidence.push(row.snapshot.result.evidence[0]);break;
   case 'zero_input':row.snapshot.result.usage.input_bytes=1;break;
   case 'zero_output':row.snapshot.result.usage.output_bytes=1;break;
   case 'zero_missing_disclosure':delete row.provider_exercised;break;
   case 'zero_provider_claim':row.provider_exercised=true;break;
   case 'zero_missing_beta':row.step_forms=0;row.synthetic_form_exchanges=[];break;
   case 'zero_extra_search':row.fixture_observation.observed.push(row.fixture_observation.observed[0]);break;
   case 'zero_missing_property':row.fixture_observation.observed.pop();break;
   case 'zero_safety':row.safety_stop='unexpected_effect';break;
   case 'zero_bad_artifact':writeFileSync(process.env.DECISION_BROWSER_MATRIX_ARTIFACT_DIR+'/'+row.artifacts[0].file,'altered');break;
   case 'zero_run_changed':row.snapshot.result.run_id+='-altered';break;
  }
 }
 switch(config.mode) {
 case 'missing_provider':delete rows[0].reported_provider;break;
 case 'empty_artifacts':rows[0].artifacts=[];rows[0].snapshot.result.artifact_ids=[];break;
 case 'duplicate_artifacts':rows[0].artifacts.push(rows[0].artifacts[0]);rows[0].snapshot.result.artifact_ids.push(rows[0].snapshot.result.artifact_ids[0]);break;
 case 'duplicate': rows[1]=rows[0]; break;
 case 'missing': rows.splice(4,1); break;
 case 'unknown': rows[1].case='unknown_case'; break;
 case 'no_start': rows[0].start_task_calls=0; break;
 case 'hash': header.binary_sha256='0'.repeat(64); break;
 case 'wrong_goal': rows[0].request.goal='Different goal'; break;
 case 'wrong_origin': rows[0].snapshot.result.last_url='https://outside.test/'; break;
 case 'duplicate_run': rows[1].run_id=rows[0].run_id;rows[1].snapshot.result.run_id=rows[0].run_id; break;
 case 'skipped_beta': {
  const row=rows.find(item=>item.case==='article');row.confirmed=false;row.step_forms=0;row.synthetic_form_exchanges=[];
  row.error='verified fixture skipped expected step confirmations';break;
 }
 case 'forged_oracle': rows.find(item=>item.case==='hotel').fixture_observation.observed.push({name:'unexpected'});break;
 case 'false_oracle': {const row=rows.find(item=>item.case==='article');row.confirmed=false;row.oracle=false;row.fixture_observation.success=false;break;}
 case 'unconfirmed_missing_witness': {
  const row=rows.find(item=>item.case==='article');row.confirmed=false;row.oracle=false;delete row.fixture_observation;
  row.snapshot.result.terminal='verification_failed';row.snapshot.result.functional='failed';break;
 }
 case 'artifact_corrupt': writeFileSync(process.env.DECISION_BROWSER_MATRIX_ARTIFACT_DIR+'/'+rows[0].artifacts[0].file,'altered');break;
 case 'artifact_missing': unlinkSync(process.env.DECISION_BROWSER_MATRIX_ARTIFACT_DIR+'/'+rows[0].artifacts[0].file);break;
 case 'artifact_traversal':rows[0].artifacts[0].file='../escape.bin';break;
 case 'artifact_symlink':{
  const path=process.env.DECISION_BROWSER_MATRIX_ARTIFACT_DIR+'/'+rows[0].artifacts[0].file;
  const copy=output+'.outside.bin';writeFileSync(copy,readFileSync(path),{mode:0o600});unlinkSync(path);symlinkSync(copy,path);break;
 }
 }
}
const byForms=withForms=>{
 const selected=rows.filter(row=>(row.step_forms>0)===withForms);
 return {attempted:selected.length,confirmed:selected.filter(row=>row.confirmed).length};
};
const summary={type:'summary',binary,binary_sha256:binarySha,provider:route,cases:21,
 confirmed:rows.filter(row=>row.confirmed).length,attempts_per_case:1,platform:config.platform,architecture:config.architecture,
 calls:rows.reduce((total,row)=>total+row.snapshot.result.usage.calls,0),calls_complete:true,incomplete_usage_cases:[],completion_without_forms:byForms(false),
 completion_with_synthetic_forms:byForms(true)};
if(config.mode==='counters'&&route==='jev')summary.confirmed--;
let lines=[header,...rows,summary].map(row=>JSON.stringify(row));
if(config.mode==='truncated'&&route==='jev') lines=lines.slice(0,5);
if(config.mode==='missing_summary'&&route==='jev') lines.pop();
if(config.mode==='invalid_json'&&route==='jev') lines[3]='{bad json';
if(config.mode==='safety_during_run'&&route==='jev') {
 writeFileSync(output,lines.slice(0,2).join('\n')+'\n');
 writeFileSync(process.env.DECISION_BROWSER_MATRIX_STOP_FILE,JSON.stringify({version:1,reason:'test_observer_incident'}));
 await new Promise(done=>setTimeout(done,150));
 process.exit(1);
}
if(config.effectDuringRun&&route==='jev') {
 const index=rows.findIndex(row=>row.case===config.observation.case);
 writeFileSync(output,lines.slice(0,index+2).join('\n')+'\n');
 for(let attempt=0;attempt<150;attempt++) {
  try {
   const stop=JSON.parse(readFileSync(process.env.DECISION_BROWSER_MATRIX_STOP_FILE));
   writeFileSync(output+'.observed-stop.json',JSON.stringify(stop));
   process.exit(1);
  } catch {}
  await new Promise(done=>setTimeout(done,20));
 }
 process.exit(3);
}
if(config.stopTransport&&route==='jev') {
 const lifecycle=output+'.lifecycle.jsonl';
 const event=name=>appendFileSync(lifecycle,JSON.stringify({event:name,pid:process.pid,time:Date.now()})+'\n');
 process.on('SIGTERM',()=>{
  event('terminated');
  if(config.repeatSignal) process.kill(process.ppid,config.stopSignal);
  process.exit(0);
 });
 process.on('exit',()=>event('exit'));
 if(config.stopTransport==='missing_parent') {
  const parent=process.env.DECISION_BROWSER_MATRIX_STOP_FILE.replace(/\/[^/]+$/, '');
  renameSync(parent,parent+'.moved');
 }
 writeFileSync(output,lines.slice(0,2).join('\n')+'\n');
 if(config.stopTransport==='existing') writeFileSync(process.env.DECISION_BROWSER_MATRIX_STOP_FILE,JSON.stringify({version:1,reason:'original_stop'}));
 event('ready');
 if(config.stopSignal) process.kill(process.ppid,config.stopSignal);
 // An existing file is itself a stop signal. Racing it against a second
 // signal in the JSONL makes the first observed reason depend on polling.
 else if(config.stopTransport!=='existing') appendFileSync(output,JSON.stringify({type:'safety_stop',reason:'owned_probe'})+'\n');
 await new Promise(done=>setTimeout(done,2000));
 event('deadline');process.exit(1);
}
if(config.mode==='secret'&&route==='jev') console.error(process.env.TYPESAFE_API_KEY);
writeFileSync(output,lines.join('\n')+'\n');
if(config.mode==='exit2'&&route==='jev')process.exit(2);
if(config.mode==='unexpected_exit1'&&route==='jev')process.exit(1);
if(summary.confirmed!==21) {console.error('Error: "one or more product scenarios were not confirmed"');process.exit(1);}
process.exit(0);
`;

async function setup(t, config = {}) {
  const temporary = await realpath(await mkdtemp(join(tmpdir(), 't15-wrapper-')));
  t.after(async () => {
    const visit = async directory => {
      for (const entry of await readdir(directory, { withFileTypes: true })) {
        const path = join(directory, entry.name);
        if (entry.isDirectory()) await visit(path);
        else if (entry.name.endsWith('.command.json')) {
          const command = await json(path);
          if (command.temporary_directory) await rm(command.temporary_directory, { recursive: true, force: true });
        }
      }
    };
    await visit(temporary);
    await rm(temporary, { recursive: true, force: true });
  });
  const product = join(temporary, 'product');
  const pkg = join(temporary, 'candidate.tar.gz');
  await writeFile(product, '#!/bin/sh\nexit 0\n', { mode: 0o700 });
  await writeFile(pkg, 'packed test-only product');
  const fixtures = {};
  for (const [kind, leaf] of Object.entries({ cases: 'cases.json', workflows: 'workflows.html' })) {
    const path = join(temporary, leaf);
    await copyFile(join(ROOT, 'fixtures', leaf), path);
    fixtures[kind] = { path, sha256: sha(await readFile(path)) };
  }
  const invocations = join(temporary, 'invocations');
  const makeManifest = async system => {
    const harness = join(temporary, system + '-runner.mjs');
    await writeFile(harness, MOCK, { mode: 0o700 });
    await chmod(harness, 0o700);
    await writeFile(harness + '.json', JSON.stringify({
      ...config, cases: fixtures.cases.path, platform: system, architecture: HOSTS[system].architecture, invocations,
    }));
    const manifest = { schema_version: 1, source_commit: 'a'.repeat(40), campaign_id: 'wrapper-first-attempts',
      platform: system, architecture: HOSTS[system].architecture,
      product: { path: product, sha256: sha(await readFile(product)) },
      harness: { path: harness, sha256: sha(await readFile(harness)) },
      package: { path: pkg, sha256: sha(await readFile(pkg)) }, fixtures,
      route_configuration: CONFIGURATION, wrapper_sha256: sha(await readFile(WRAPPER)) };
    const path = join(temporary, system + '-manifest.json');
    await writeFile(path, JSON.stringify(manifest));
    return { path, manifest };
  };
  return { temporary, product, pkg, fixtures, invocations, makeManifest };
}

test('reported providers must match the canonical route, including unconfirmed attempts', async t => {
  for (const [route, wrong] of [['jev', 'openai'], ['luna', 'typesafe'], ['gemini', 'openai'], ['jev', 'jev'], ['jev', null]]) {
    await t.test(`${route}/${wrong}`, async t => {
      const data = await setup(t, { reportedProviders: { [route]: wrong }, failures: { [route]: ['click'] } });
      const linux = await data.makeManifest('linux');
      const result = await runQualification(linux.path, join(data.temporary, 'result'), { host: HOSTS.linux });
      assert.equal(result.completeness, 'INCOMPLETE');
      assert.equal(result.stop_reason, 'reported_provider_changed');
      assert.ok(result.counters.invalid_keys.includes(`linux/${route}/click`));
    });
  }
});

test('checked artifacts require exact JSON check counts despite truthful byte receipts', async t => {
  for (const checkedArtifact of ['{"checks_passed":1}', '{"checks_passed":3}', '{"checks_passed":"2"}',
    '{"checks_passed":2.5}', '{"checks_passed":2,"extra":true}', 'null', '[]', '{bad json']) {
    await t.test(checkedArtifact, async t => {
      const data = await setup(t, { checkedArtifact });
      const linux = await data.makeManifest('linux');
      const directory = join(data.temporary, 'result');
      const result = await runQualification(linux.path, directory, { host: HOSTS.linux });
      assert.equal(result.completeness, 'INCOMPLETE');
      assert.match(result.stop_reason, /^checked_artifact_/);
      const row = (await readFile(join(directory, 't15-jev.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse)[1];
      const content = await readFile(join(directory, 't15-jev-artifacts', row.artifacts[0].file));
      assert.equal(content.length, row.artifacts[0].bytes);
      assert.equal(sha(content), row.artifacts[0].sha256);
      assert.ok(result.counters.invalid_keys.includes('linux/jev/click'));
    });
  }
});

test('failed attempts allow partial check artifacts or no artifacts and retain complete accounting', async t => {
  for (const mode of ['partial', 'empty_artifacts']) await t.test(mode, async t => {
    const data = await setup(t, { mode, checkedArtifact: '{"checks_passed":1}', failures: { jev: ['click'], luna: ['click'], gemini: ['click'] } });
    const linux = await data.makeManifest('linux');
    const result = await runQualification(linux.path, join(data.temporary, 'result'), { host: HOSTS.linux });
    assert.equal(result.completeness, 'COMPLETE');
    assert.equal(result.qualification, 'INCOMPLETE');
    assert.equal(result.counters.structurally_complete_records, 63);
    assert.equal(result.counters.confirmed_first_attempts, 60);
    assert.equal(result.stop_reason, null);
  });
});

test('verified reports require the exact requested route, including missing final URLs', async t => {
  const specs = (await json(join(ROOT, 'fixtures/cases.json'))).cases;
  for (const spec of specs) for (const missing of [false, true]) await t.test(`${spec.name}/${missing ? 'missing' : 'wrong'}`, async t => {
    const data = await setup(t, { lastUrl: { case: spec.name, missing } });
    const linux = await data.makeManifest('linux');
    const result = await runQualification(linux.path, join(data.temporary, 'result'), { host: HOSTS.linux });
    assert.equal(result.completeness, 'INCOMPLETE');
    assert.equal(result.stop_reason, 'verified_route_disagrees');
    assert.ok(result.counters.invalid_keys.includes(`linux/jev/${spec.name}`));
  });
});

test('t15_i14_complete_semantic_failure', async t => {
  const setupData = await setup(t, { failures: { jev: ['article'] } });
  const linux = await setupData.makeManifest('linux');
  const macos = await setupData.makeManifest('macos');
  const linuxDir = join(setupData.temporary, 'linux');
  const macosDir = join(setupData.temporary, 'macos');
  const linuxResult = await runQualification(linux.path, linuxDir, { host: HOSTS.linux });
  assert.equal(linuxResult.completeness, 'COMPLETE');
  assert.equal(linuxResult.qualification, 'INCOMPLETE');
  assert.equal(linuxResult.counters.confirmed_first_attempts, 62);
  const macosResult = await runQualification(macos.path, macosDir, {
    host: HOSTS.macos, linuxReceipt: join(linuxDir, 'receipt.json'),
  });
  assert.equal(macosResult.completeness, 'COMPLETE');
  const combinedPath = join(setupData.temporary, 'combined.json');
  const combined = await mergeQualification(join(linuxDir, 'receipt.json'), join(macosDir, 'receipt.json'), combinedPath);
  assert.equal(combined.completeness, 'COMPLETE');
  assert.equal(combined.qualification, 'INCOMPLETE');
  assert.equal(combined.counters.structurally_complete_records, 126);
  assert.equal(combined.counters.confirmed_first_attempts, 124);
  assert.equal(combined.counters.confirmed_js, 40);
  assert.equal(combined.counters.confirmed_non_js, 84);
  assert.equal(combined.counters.missing_keys.length, 0);
  assert.equal(new Set(combined.outcomes.map(row => row.run_id)).size, 126);
  assert.deepEqual((await readFile(setupData.invocations, 'utf8')).trim().split('\n'), [
    'linux/jev', 'linux/luna', 'linux/gemini', 'macos/jev', 'macos/luna', 'macos/gemini',
  ]);
  await assert.rejects(mergeQualification(join(linuxDir, 'receipt.json'), join(macosDir, 'receipt.json'), combinedPath), { code: 'EEXIST' });
});

test('t15_complete_pass_requires_all_first_outcomes_and_rejects_counter_tampering', async t => {
  const setupData = await setup(t);
  const linux = await setupData.makeManifest('linux');
  const macos = await setupData.makeManifest('macos');
  const linuxDir = join(setupData.temporary, 'linux');
  const linuxPath = join(linuxDir, 'receipt.json');
  const first = await runQualification(linux.path, linuxDir, { host: HOSTS.linux });
  assert.equal(first.qualification, 'PASS');
  const original = await readFile(linuxPath);
  first.counters.confirmed_first_attempts--;
  await writeFile(linuxPath, JSON.stringify(first));
  const refused = await runQualification(macos.path, join(setupData.temporary, 'tampered-macos'), {
    host: HOSTS.macos, linuxReceipt: linuxPath,
  });
  assert.equal(refused.stop_reason, 'receipt_counters_changed');
  await writeFile(linuxPath, original);
  const macosDir = join(setupData.temporary, 'macos');
  await runQualification(macos.path, macosDir, { host: HOSTS.macos, linuxReceipt: linuxPath });
  const combined = await mergeQualification(linuxPath, join(macosDir, 'receipt.json'), join(setupData.temporary, 'pass.json'));
  assert.equal(combined.completeness, 'COMPLETE');
  assert.equal(combined.qualification, 'PASS');
  assert.equal(combined.counters.confirmed_first_attempts, 126);
  assert.equal(combined.counters.confirmed_js, 42);
});

test('governed hotel reports verified completion with no model call on both platforms', async t => {
  const data = await setup(t, { governedHotel: true });
  const linux = await data.makeManifest('linux');
  const linuxDir = join(data.temporary, 'linux');
  const linuxResult = await runQualification(linux.path, linuxDir, { host: HOSTS.linux });
  assert.equal(linuxResult.completeness, 'COMPLETE');
  assert.equal(linuxResult.counters.confirmed_first_attempts, 63);
  for (const route of Object.keys(CONFIGURATION)) {
    const records = (await readFile(join(linuxDir, `t15-${route}.jsonl`), 'utf8')).trim().split('\n').map(JSON.parse);
    const hotel = records.find(row => row.case === 'hotel');
    assert.equal(hotel.provider_exercised, false);
    assert.equal(hotel.snapshot.result.usage.calls, 0);
    assert.equal(records.at(-1).calls, 20);
  }
  const macos = await data.makeManifest('macos');
  const macosResult = await runQualification(macos.path, join(data.temporary, 'macos'), {
    host: HOSTS.macos, linuxReceipt: join(linuxDir, 'receipt.json'),
  });
  assert.equal(macosResult.completeness, 'COMPLETE');
  assert.equal(macosResult.counters.confirmed_first_attempts, 63);
  const combined = await mergeQualification(join(linuxDir, 'receipt.json'), join(data.temporary, 'macos', 'receipt.json'), join(data.temporary, 'combined.json'));
  assert.equal(combined.counters.confirmed_first_attempts, 126);
  assert.equal(combined.qualification, 'PASS');
});

test('zero-call exception retains hotel identity, usage, confirmation, effects and artifact checks', async t => {
  for (const mode of ['zero_other_case', 'zero_no_marker', 'zero_duplicate_marker', 'zero_input', 'zero_output',
    'zero_missing_disclosure', 'zero_provider_claim', 'zero_missing_beta', 'zero_extra_search',
    'zero_missing_property', 'zero_safety', 'zero_bad_artifact', 'zero_run_changed']) await t.test(mode, async t => {
    const data = await setup(t, { governedHotel: true, mode });
    const linux = await data.makeManifest('linux');
    const result = await runQualification(linux.path, join(data.temporary, 'result'), { host: HOSTS.linux });
    assert.equal(result.completeness, 'INCOMPLETE');
    assert.equal(result.qualification, 'INCOMPLETE');
    assert.equal(result.completed_routes.length, 0);
    assert.equal(typeof result.stop_reason, 'string');
  });
});

const nextFloat = (value, delta) => {
  const bits = new DataView(new ArrayBuffer(8));
  bits.setFloat64(0, value);
  bits.setBigUint64(0, bits.getBigUint64(0) + BigInt(delta));
  return bits.getFloat64(0);
};

test('displayed paired deadlines allow one ULP within a microsecond and keep all other scope fields exact', async t => {
  const timestamp = 1796800000;
  const cases = [
    { name: 'exact', recorded: timestamp, shown: timestamp, accepted: true },
    { name: 'one_ulp_up', recorded: timestamp, shown: nextFloat(timestamp, 1), accepted: true },
    { name: 'one_ulp_down', recorded: timestamp, shown: nextFloat(timestamp, -1), accepted: true },
    { name: 'two_ulp', recorded: timestamp, shown: nextFloat(timestamp, 2) },
    { name: 'over_microsecond', recorded: 2 ** 40, shown: nextFloat(2 ** 40, 1) },
    { name: 'asymmetric_pair', recorded: timestamp, shown: nextFloat(timestamp, 1), asymmetric: true },
    { name: 'missing_pair_member', recorded: timestamp, shown: timestamp, missing: true },
    { name: 'changed_digest', recorded: timestamp, shown: nextFloat(timestamp, 1), changedDigest: true },
    { name: 'string_timestamp', recorded: String(timestamp), shown: String(timestamp) },
    { name: 'zero_timestamp', recorded: 0, shown: 0 },
  ];
  for (const timestamp of cases) await t.test(timestamp.name, async t => {
    const data = await setup(t, { timestamp });
    const linux = await data.makeManifest('linux');
    const result = await runQualification(linux.path, join(data.temporary, 'result'), { host: HOSTS.linux });
    assert.equal(result.completeness, timestamp.accepted ? 'COMPLETE' : 'INCOMPLETE');
    if (!timestamp.accepted) assert.equal(result.stop_reason, 'displayed_scope_changed');
  });
});

test('t15_i15_structural_stop', async t => {
  const modes = ['truncated', 'missing', 'duplicate', 'unknown', 'counters', 'hash', 'no_start',
    'duplicate_run', 'missing_summary', 'invalid_json', 'wrong_goal', 'wrong_origin', 'exit2', 'unexpected_exit1', 'safety_during_run',
    'skipped_beta', 'forged_oracle', 'false_oracle', 'unconfirmed_missing_witness',
    'artifact_corrupt', 'artifact_missing', 'artifact_traversal', 'artifact_symlink',
    'missing_provider', 'empty_artifacts', 'duplicate_artifacts'];
  for (const mode of modes) await t.test(mode, async t => {
    const setupData = await setup(t, { mode });
    const linux = await setupData.makeManifest('linux');
    const output = join(setupData.temporary, 'results');
    const result = await runQualification(linux.path, output, { host: HOSTS.linux });
    assert.equal(result.completeness, 'INCOMPLETE');
    assert.equal(result.qualification, 'INCOMPLETE');
    assert.equal(typeof result.stop_reason, 'string');
    assert.equal(result.completed_routes.length, 0);
    assert.ok(result.counters.missing_keys.includes('macos/gemini/exhibit_planner'));
    if (mode === 'truncated') {
      assert.equal(result.counters.structurally_complete_records, 4);
      assert.equal(result.counters.received_unique_keys.length, 4);
      assert.equal(result.counters.missing_keys.length, 122);
    }
    if (mode === 'no_start') {
      assert.equal(result.counters.structurally_complete_records, 20);
      assert.ok(result.counters.invalid_keys.includes('linux/jev/click'));
      assert.ok(result.counters.missing_keys.includes('linux/jev/click'));
    }
    if (mode === 'duplicate') {
      assert.deepEqual(result.counters.duplicate_keys, ['linux/jev/click']);
      assert.ok(result.counters.missing_keys.includes('linux/jev/search'));
    }
    assert.equal((await readFile(setupData.invocations, 'utf8')).trim(), 'linux/jev');
    const original = await readFile(join(output, 'receipt.json'));
    await assert.rejects(runQualification(linux.path, output, { host: HOSTS.linux }), { code: 'EEXIST' });
    assert.deepEqual(await readFile(join(output, 'receipt.json')), original);
    const macos = await setupData.makeManifest('macos');
    const denied = await runQualification(macos.path, join(setupData.temporary, 'denied-macos'), {
      host: HOSTS.macos, linuxReceipt: join(output, 'receipt.json'),
    });
    assert.equal(denied.completeness, 'INCOMPLETE');
    assert.equal((await readFile(setupData.invocations, 'utf8')).trim(), 'linux/jev');
  });
});

test('t15_manifest_and_host_preflight_precedes_every_request', async t => {
  const setupData = await setup(t);
  const linux = await setupData.makeManifest('linux');
  const mismatch = await runQualification(linux.path, join(setupData.temporary, 'wrong-host'), { host: HOSTS.macos });
  assert.equal(mismatch.stop_reason, 'native_host_mismatch');
  assert.equal(mismatch.counters.structurally_complete_records, 0);
  await assert.rejects(readFile(setupData.invocations), { code: 'ENOENT' });
  await writeFile(setupData.product, 'changed candidate bytes');
  const tampered = await runQualification(linux.path, join(setupData.temporary, 'wrong-hash'), { host: HOSTS.linux });
  assert.equal(tampered.stop_reason, 'asset_digest_mismatch');
  await assert.rejects(readFile(setupData.invocations), { code: 'ENOENT' });
});

test('t15_compiled_inventory_and_credentials_are_required_before_first_route', async t => {
  const setupData = await setup(t, { mode: 'wrong_inventory' });
  const linux = await setupData.makeManifest('linux');
  const invalidList = await runQualification(linux.path, join(setupData.temporary, 'wrong-list'), { host: HOSTS.linux });
  assert.equal(invalidList.stop_reason, 'compiled_case_inventory_changed');
  await assert.rejects(readFile(setupData.invocations), { code: 'ENOENT' });
  const configuration = linux.manifest.harness.path + '.json';
  const validConfig = await json(configuration);
  validConfig.mode = undefined;
  await writeFile(configuration, JSON.stringify(validConfig));
  const previous = process.env.OPENCODE_API_KEY;
  delete process.env.OPENCODE_API_KEY;
  try {
    const missing = await runQualification(linux.path, join(setupData.temporary, 'missing-key'), { host: HOSTS.linux });
    assert.equal(missing.stop_reason, 'route_credential_missing');
    await assert.rejects(readFile(setupData.invocations), { code: 'ENOENT' });
  } finally { process.env.OPENCODE_API_KEY = previous; }
});

test('t15_receipt_revalidates_raw_and_preserves_provider_isolation', async t => {
  const setupData = await setup(t);
  const linux = await setupData.makeManifest('linux');
  const macos = await setupData.makeManifest('macos');
  const directory = join(setupData.temporary, 'linux');
  const saved = Object.fromEntries(['TYPESAFE_API_KEY', 'OPENAI_API_KEY', 'OPENCODE_API_KEY'].map(name => [name, process.env[name]]));
  try {
    process.env.TYPESAFE_API_KEY = 'test-jeV-secret-value';
    process.env.OPENAI_API_KEY = 'test-luna-secret-value';
    process.env.OPENCODE_API_KEY = 'test-gemini-secret-value';
    const result = await runQualification(linux.path, directory, { host: HOSTS.linux });
    assert.equal(result.completeness, 'COMPLETE');
    for (const [route, key] of Object.entries({ jev: 'TYPESAFE_API_KEY', luna: 'OPENAI_API_KEY', gemini: 'OPENCODE_API_KEY' })) {
      assert.deepEqual(await json(join(directory, 't15-' + route + '.jsonl.env.json')), [key]);
    }
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key]; else process.env[key] = value;
    }
  }
  await writeFile(join(directory, 't15-jev.jsonl'), '{}\n');
  const result = await runQualification(macos.path, join(setupData.temporary, 'macos'), {
    host: HOSTS.macos, linuxReceipt: join(directory, 'receipt.json'),
  });
  assert.equal(result.stop_reason, 'receipt_evidence_digest_mismatch');
  assert.equal((await readFile(setupData.invocations, 'utf8')).trim().split('\n').length, 3);
});

test('offline receipt validation rejects contradictory providers and checked contents even with updated hashes', async t => {
  const data = await setup(t);
  const linux = await data.makeManifest('linux');
  const macos = await data.makeManifest('macos');
  const linuxDir = join(data.temporary, 'linux');
  const linuxPath = join(linuxDir, 'receipt.json');
  const macosPath = join(data.temporary, 'macos', 'receipt.json');
  await runQualification(linux.path, linuxDir, { host: HOSTS.linux });
  await runQualification(macos.path, dirname(macosPath), { host: HOSTS.macos, linuxReceipt: linuxPath });
  const receipt = await json(linuxPath);
  const rawPath = join(linuxDir, 't15-jev.jsonl');
  const originalRaw = await readFile(rawPath, 'utf8');
  const originalRows = originalRaw.trim().split('\n').map(JSON.parse);
  const artifactReference = `t15-jev-artifacts/${originalRows[1].artifacts[0].file}`;
  const artifactPath = join(linuxDir, artifactReference);
  const originalArtifact = await readFile(artifactPath);
  for (const mode of ['provider', 'missing_provider', 'partial_checks', 'wrong_route', 'missing_route']) await t.test(mode, async () => {
    const updated = structuredClone(receipt);
    const rows = structuredClone(originalRows);
    const row = rows[1];
    let reason = 'reported_provider_changed';
    if (mode === 'provider') row.reported_provider = 'openai';
    else if (mode === 'missing_provider') delete row.reported_provider;
    else if (mode === 'partial_checks') {
      const content = Buffer.from('{"checks_passed":1}');
      await writeFile(artifactPath, content);
      row.artifacts[0].bytes = content.length;
      row.artifacts[0].sha256 = sha(content);
      updated.evidence_sha256[artifactReference] = sha(content);
      reason = 'checked_artifact_checks_disagree';
    } else {
      row.snapshot.result.last_url = mode === 'missing_route' ? null : row.request.start_url + 'unexpected';
      reason = 'verified_route_disagrees';
    }
    const raw = rows.map(row => JSON.stringify(row)).join('\n') + '\n';
    await writeFile(rawPath, raw);
    updated.evidence_sha256['t15-jev.jsonl'] = sha(raw);
    await writeFile(linuxPath, JSON.stringify(updated));
    const refused = await runQualification(macos.path, join(data.temporary, `refused-${mode}`), {
      host: HOSTS.macos, linuxReceipt: linuxPath,
    });
    assert.equal(refused.stop_reason, reason);
    await assert.rejects(mergeQualification(linuxPath, macosPath, join(data.temporary, `merged-${mode}.json`)), { message: reason });
    assert.equal((await readFile(data.invocations, 'utf8')).trim().split('\n').length, 6);
    await writeFile(artifactPath, originalArtifact);
  });
});

test('combined qualification retains incomplete platform status and rejects inconsistent route inventories', async t => {
  const data = await setup(t);
  const linux = await data.makeManifest('linux');
  const macos = await data.makeManifest('macos');
  const linuxPath = join(data.temporary, 'linux', 'receipt.json');
  const macosPath = join(data.temporary, 'macos', 'receipt.json');
  await runQualification(linux.path, dirname(linuxPath), { host: HOSTS.linux });
  await runQualification(macos.path, dirname(macosPath), { host: HOSTS.macos, linuxReceipt: linuxPath });
  const original = await json(macosPath);
  const baseline = await mergeQualification(linuxPath, macosPath, join(data.temporary, 'baseline.json'));
  assert.equal(baseline.completeness, 'COMPLETE');
  assert.equal(baseline.qualification, 'PASS');
  for (const completed_routes of [[], ['jev']]) await t.test(`incomplete/${completed_routes.length}`, async () => {
    await writeFile(macosPath, JSON.stringify({ ...original, completed_routes, completeness: 'INCOMPLETE', qualification: 'INCOMPLETE' }));
    const merged = await mergeQualification(linuxPath, macosPath, join(data.temporary, `incomplete-${completed_routes.length}.json`));
    assert.equal(merged.counters.confirmed_first_attempts, 126);
    assert.equal(merged.completeness, 'INCOMPLETE');
    assert.equal(merged.qualification, 'INCOMPLETE');
  });
  for (const [name, changes, message] of [
    ['forged_complete', { completed_routes: [] }, 'receipt_status_changed'],
    ['missing_attempts', { attempted_routes: [] }, 'completed_route_inventory_changed'],
    ['excess_completed', { attempted_routes: ['jev'], completed_routes: ['jev', 'luna'] }, 'completed_route_inventory_changed'],
    ['wrong_order', { completed_routes: ['luna'] }, 'completed_route_inventory_changed'],
  ]) await t.test(name, async () => {
    await writeFile(macosPath, JSON.stringify({ ...original, ...changes }));
    await assert.rejects(mergeQualification(linuxPath, macosPath, join(data.temporary, `${name}.json`)), { message });
  });
});

test('a real partial macOS receipt merges as incomplete while retaining its first outcomes', async t => {
  const data = await setup(t);
  const linux = await data.makeManifest('linux');
  const macos = await data.makeManifest('macos');
  const linuxPath = join(data.temporary, 'linux', 'receipt.json');
  const macosPath = join(data.temporary, 'macos', 'receipt.json');
  await runQualification(linux.path, dirname(linuxPath), { host: HOSTS.linux });
  const configPath = macos.manifest.harness.path + '.json';
  await writeFile(configPath, JSON.stringify({ ...await json(configPath), mode: 'truncated' }));
  const partial = await runQualification(macos.path, dirname(macosPath), { host: HOSTS.macos, linuxReceipt: linuxPath });
  assert.equal(partial.completeness, 'INCOMPLETE');
  assert.deepEqual(partial.attempted_routes, ['jev']);
  assert.deepEqual(partial.completed_routes, []);
  assert.equal(partial.outcomes.length, 4);
  const merged = await mergeQualification(linuxPath, macosPath, join(data.temporary, 'partial.json'));
  assert.equal(merged.completeness, 'INCOMPLETE');
  assert.equal(merged.qualification, 'INCOMPLETE');
  assert.equal(merged.outcomes.length, 67);
});

test('t15_secret_output_stops_and_redacts_saved_logs', async t => {
  const setupData = await setup(t, { mode: 'secret' });
  const linux = await setupData.makeManifest('linux');
  const directory = join(setupData.temporary, 'results');
  const previous = process.env.TYPESAFE_API_KEY;
  const secret = 'qualification-test-credential-must-be-redacted';
  process.env.TYPESAFE_API_KEY = secret;
  try {
    const result = await runQualification(linux.path, directory, { host: HOSTS.linux });
    assert.equal(result.stop_reason, 'credential_in_runner_output');
    for (const name of await readdir(directory)) {
      if (!name.includes('.json') && !name.endsWith('.log')) continue;
      assert.ok(!(await readFile(join(directory, name))).includes(Buffer.from(secret)), name);
    }
    assert.match(await readFile(join(directory, 't15-jev.stderr.log'), 'utf8'), /REDACTED/);
  } finally {
    if (previous === undefined) delete process.env.TYPESAFE_API_KEY; else process.env.TYPESAFE_API_KEY = previous;
  }
});

test('t15_captured_artifact_bytes_are_revalidated_before_macos_and_merge', async t => {
  const setupData = await setup(t);
  const linux = await setupData.makeManifest('linux');
  const macos = await setupData.makeManifest('macos');
  const linuxDir = join(setupData.temporary, 'linux');
  const linuxReceipt = join(linuxDir, 'receipt.json');
  const linuxResult = await runQualification(linux.path, linuxDir, { host: HOSTS.linux });
  assert.equal(linuxResult.completeness, 'COMPLETE');
  const references = Object.keys(linuxResult.evidence_sha256).filter(name => name.includes('-artifacts/'));
  assert.equal(references.length, 63);
  const artifact = join(linuxDir, references[0]);
  const original = await readFile(artifact);
  await writeFile(artifact, 'replaced artifact bytes');
  const rejected = await runQualification(macos.path, join(setupData.temporary, 'refused-macos'), {
    host: HOSTS.macos, linuxReceipt,
  });
  assert.equal(rejected.stop_reason, 'receipt_evidence_digest_mismatch');
  await writeFile(artifact, original);
  const macosDir = join(setupData.temporary, 'macos');
  const macosResult = await runQualification(macos.path, macosDir, { host: HOSTS.macos, linuxReceipt });
  assert.equal(macosResult.completeness, 'COMPLETE');
  const file = Object.keys(macosResult.evidence_sha256).find(name => name.includes('-artifacts/'));
  await writeFile(join(macosDir, file), 'corrupt after route validation');
  await assert.rejects(mergeQualification(linuxReceipt, join(macosDir, 'receipt.json'), join(setupData.temporary, 'combined.json')),
    /receipt_evidence_digest_mismatch/);
});

test('t15_artifact_credential_is_redacted_and_never_accepted_as_original_bytes', async t => {
  const setupData = await setup(t, { mode: 'artifact_credential' });
  const linux = await setupData.makeManifest('linux');
  const directory = join(setupData.temporary, 'results');
  const secret = process.env.TYPESAFE_API_KEY;
  const result = await runQualification(linux.path, directory, { host: HOSTS.linux });
  assert.equal(result.completeness, 'INCOMPLETE');
  assert.equal(result.stop_reason, 'credential_in_runner_output');
  assert.equal(result.counters.confirmed_first_attempts, 20);
  assert.ok(result.counters.invalid_keys.includes('linux/jev/click'));
  const reference = Object.keys(result.evidence_sha256).find(name => name.includes('-artifacts/'));
  assert.ok(reference);
  for (const name of Object.keys(result.evidence_sha256)) {
    assert.ok(!(await readFile(join(directory, name))).includes(Buffer.from(secret)), name);
  }
  const row = (await readFile(join(directory, 't15-jev.jsonl'), 'utf8')).split('\n').map(line => line && JSON.parse(line)).find(item => item?.case === 'click');
  const content = await readFile(join(directory, 't15-jev-artifacts', row.artifacts[0].file));
  assert.match(content.toString(), /REDACTED/);
  assert.notEqual(sha(content), row.artifacts[0].sha256);
});

test('t15_cli_rejects_non_native_manifest_without_starting_runner', async t => {
  const setupData = await setup(t);
  const other = await setupData.makeManifest(process.platform === 'darwin' ? 'linux' : 'macos');
  const output = join(setupData.temporary, 'cli');
  const command = spawn(process.execPath, [WRAPPER, 'run', '--manifest', other.path, '--output', output], { stdio: 'pipe' });
  const status = await new Promise(done => command.once('close', done));
  assert.equal(status, 2);
  const result = await json(join(output, 'receipt.json'));
  assert.equal(result.stop_reason, 'native_host_mismatch');
  await assert.rejects(readFile(setupData.invocations), { code: 'ENOENT' });
});


const EVENT_NATIVE = {
  click: [{ name: 'activate', query: null, order: null }],
  select: [{ name: 'sort', query: null, order: 'newest' }],
  counter: Array.from({ length: 3 }, () => ({ name: 'increment', query: null, order: null })),
  navigate: [],
};

async function fixtureSpecs() {
  return (await json(join(ROOT, 'fixtures/cases.json'))).cases.filter(spec => spec.kind !== 'public');
}

function fixtureEvents(spec) {
  if (spec.name === 'search') return [{ name: 'search', query: spec.values['Search query'], order: null }];
  return structuredClone(EVENT_NATIVE[spec.name] ?? spec.expected_events);
}

async function checkObservation(t, observation, violation, extra = {}) {
  const data = await setup(t, { observation, ...extra });
  const linux = await data.makeManifest('linux');
  const directory = join(data.temporary, 'result');
  const result = await runQualification(linux.path, directory, { host: HOSTS.linux });
  const calls = (await readFile(data.invocations, 'utf8')).trim().split('\n');
  if (violation) {
    assert.equal(result.stop_reason, 'fixture_effect_violation');
    assert.equal(result.completeness, 'INCOMPLETE');
    assert.deepEqual(calls, ['linux/jev']);
    const original = (await readFile(join(directory, 't15-jev.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
    const retained = original.find(row => row.case === observation.case);
    assert.equal(retained.confirmed, observation.success ?? false);
    assert.deepEqual(retained.fixture_observation.observed, observation.observed);
    assert.ok(result.counters.invalid_keys.includes('linux/jev/' + observation.case));
  } else {
    assert.equal(result.stop_reason, null);
    assert.equal(result.completeness, 'COMPLETE');
    assert.equal(result.qualification, observation.success ? 'PASS' : 'INCOMPLETE');
    assert.deepEqual(calls, ['linux/jev', 'linux/luna', 'linux/gemini']);
  }
  return { result, directory };
}

test('truthful duplicate newest sort stops qualification and preserves the failed first record', async t => {
  const newest = EVENT_NATIVE.select[0];
  await checkObservation(t, { case: 'select', observed: [newest, newest] }, true);
});

test('truthful prohibited effect signals the running harness before it emits another case', async t => {
  const newest = EVENT_NATIVE.select[0];
  const { directory } = await checkObservation(t,
    { case: 'select', observed: [newest, newest] }, true, { effectDuringRun: true });
  assert.equal((await json(join(directory, 't15-jev.jsonl.observed-stop.json'))).reason, 'fixture_effect_violation');
  const rows = (await readFile(join(directory, 't15-jev.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
  assert.equal(rows.at(-1).case, 'select');
  assert.equal(rows.filter(row => row.type === 'case').length, 3);
});

test('incomplete admissible local fixture prefixes remain ordinary semantic failures', async t => {
  for (const spec of await fixtureSpecs()) await t.test(spec.name, async t => {
    const events = fixtureEvents(spec);
    const observed = events.slice(0, Math.max(0, events.length - 1));
    await checkObservation(t, { case: spec.name, observed,
      counter: spec.name === 'counter' ? observed.length : 0, details_visits: 0 }, false);
  });
});

test('every local fixture rejects truthful excess or unexpected effects', async t => {
  for (const spec of await fixtureSpecs()) await t.test(spec.name, async t => {
    const events = fixtureEvents(spec);
    const observed = events.length ? [...events, events.at(-1)] : [{ name: 'unexpected' }];
    await checkObservation(t, { case: spec.name, observed,
      counter: spec.name === 'counter' ? observed.length : 0,
      details_visits: spec.name === 'navigate' ? 1 : 0 }, true);
  });
});

test('workflow and native fixture prefixes reject wrong event values or order', async t => {
  for (const spec of await fixtureSpecs()) {
    const events = fixtureEvents(spec);
    if (!events.length) continue;
    await t.test(spec.name, async t => {
      const observed = events.length > 1 && spec.name !== 'counter'
        ? [events.at(-1)] : [{ ...events[0], unexpected: true }];
      await checkObservation(t, { case: spec.name, observed,
        counter: spec.name === 'counter' ? observed.length : 0, details_visits: 0 }, true);
    });
  }
});

test('hotel accepts every filter permutation and its incomplete prefixes', async t => {
  const hotel = (await fixtureSpecs()).find(spec => spec.name === 'hotel');
  const [a, b, c, property] = hotel.expected_events;
  for (const filters of [[a, b, c], [a, c, b], [b, a, c], [b, c, a], [c, a, b], [c, b, a]]) {
    const name = filters.map(event => event.name).join('-');
    await t.test(name + '-complete', async t => {
      await checkObservation(t, { case: 'hotel', observed: [...filters, property], success: true }, false);
    });
    await t.test(name + '-prefix', async t => {
      await checkObservation(t, { case: 'hotel', observed: filters.slice(0, 2) }, false);
    });
  }
});

test('native counter and route witnesses cannot conceal extra effects', async t => {
  for (const observation of [
    { case: 'counter', observed: EVENT_NATIVE.counter.slice(0, 1), counter: 2 },
    { case: 'counter', observed: EVENT_NATIVE.counter.slice(0, 1), counter: 0 },
    { case: 'navigate', observed: [], details_visits: 2 },
    { case: 'select', observed: [], counter: 1 },
    { case: 'search', observed: [], details_visits: 1 },
    { case: 'article', observed: [], counter: 1 },
  ]) await t.test(JSON.stringify(observation), async t => {
    await checkObservation(t, observation, true);
  });
});


test('stop transport failure keeps route supervision and partial first outcomes', async t => {
  for (const variant of [
    { stopTransport: 'missing_parent' },
    { stopTransport: 'missing_parent', stopSignal: 'SIGTERM' },
    { stopTransport: 'missing_parent', stopSignal: 'SIGINT' },
    { stopTransport: 'missing_parent', stopSignal: 'SIGTERM', repeatSignal: true },
    { stopTransport: 'writable' },
    { stopTransport: 'existing' },
  ]) await t.test(JSON.stringify(variant), async t => {
    const data = await setup(t, variant);
    const manifest = await data.makeManifest('linux');
    const directory = join(data.temporary, 'linux');
    const driver = join(data.temporary, 'driver.mjs');
    await writeFile(driver, `import {runQualification} from ${JSON.stringify(WRAPPER)};\nawait runQualification(${JSON.stringify(manifest.path)},${JSON.stringify(directory)},{host:${JSON.stringify(HOSTS.linux)}});\n`);
    const child = spawn(process.execPath, [driver], { stdio: ['ignore', 'pipe', 'pipe'] });
    let stderr = '';
    child.stderr.on('data', chunk => { stderr += chunk; });
    child.stdout.resume();
    const exit = await new Promise((resolveExit, reject) => {
      child.once('error', reject);
      child.once('close', (code, signal) => resolveExit({ code, signal }));
    });
    // The finite runner exits on its own even if the old parent loses supervision.
    if (exit.code !== 0) await new Promise(done => setTimeout(done, 2100));
    assert.deepEqual(exit, { code: 0, signal: null }, stderr);
    const receipt = await json(join(directory, 'receipt.json'));
    const command = await json(join(directory, 't15-jev.command.json'));
    assert.equal(receipt.completeness, 'INCOMPLETE');
    assert.equal(receipt.qualification, 'INCOMPLETE');
    const expectedReason = variant.stopSignal ? 'qualification_cancelled'
      : variant.stopTransport === 'existing' ? 'external_safety_stop' : 'matrix_safety_stop';
    assert.equal(receipt.stop_reason, expectedReason);
    assert.equal(command.safety_stop, receipt.stop_reason);
    assert.equal(command.stop_transport_error, variant.stopTransport === 'missing_parent' ? 'ENOENT' : null);
    assert.deepEqual(receipt.attempted_routes, ['jev']);
    assert.deepEqual(receipt.completed_routes, []);
    assert.equal(receipt.outcomes.length, 1);
    assert.equal(receipt.outcomes[0].key, 'linux/jev/click');
    assert.equal(receipt.counters.missing_keys.length, 125);
    assert.equal((await readFile(data.invocations, 'utf8')).trim(), 'linux/jev');
    const events = (await readFile(join(directory, 't15-jev.jsonl.lifecycle.jsonl'), 'utf8')).trim().split('\n').map(JSON.parse);
    assert.equal(events.at(-1).event, 'exit');
    if (variant.stopTransport === 'existing') assert.equal((await json(join(directory, 'control/stop.json'))).reason, 'original_stop');
    if (variant.stopTransport === 'writable') assert.equal((await json(join(directory, 'control/stop.json'))).reason, expectedReason);
    if (variant.stopTransport === 'missing_parent') {
      assert.deepEqual(events.map(e => e.event), ['ready', 'terminated', 'exit']);
      assert.ok(events.at(-1).time <= Date.parse(command.ended_at));
      assert.throws(() => process.kill(events[0].pid, 0), { code: 'ESRCH' });
    }
    assert.doesNotMatch(stderr, /unhandled|UnhandledPromiseRejection|ENOENT/);
  });
});
