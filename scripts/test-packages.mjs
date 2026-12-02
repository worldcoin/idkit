import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { candidatePackages, installConsumer } from "./package-consumer.mjs";

const candidate = candidatePackages();
const scratch = installConsumer(candidate);
function run(cmd, args, cwd = scratch) {
  const result = spawnSync(cmd, args, { cwd, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}
const body = `
const assert = require('node:assert/strict');
assert.throws(() => require.resolve('expo-crypto'), {code:'MODULE_NOT_FOUND'}, 'Ordinary consumers must not install Expo Crypto');
Object.defineProperty(globalThis, 'crypto', {value: undefined, configurable: true});
const loadNullifier = NULLIFIER_IMPORT;
for (const specifier of [
  '@worldcoin/idkit-server', '@worldcoin/idkit-server/nullifier',
  '@worldcoin/idkit-core', '@worldcoin/idkit-core/nullifier',
  '@worldcoin/idkit', '@worldcoin/idkit/nullifier', '@worldcoin/idkit/hooks',
]) {
  const {Nullifier} = await loadNullifier(specifier);
  const value = Nullifier.fromHex('0x01A');
  assert.equal(value.toBigInt(), 26n, specifier);
  const hex = '0x' + '0'.repeat(62) + '1a';
  const canonical = 'nil_' + hex.slice(2);
  assert.equal(value.toHex(), hex);
  assert.equal(value.toCanonicalString(), canonical);
  assert.equal(Nullifier.fromCanonicalString(canonical).toBigInt(), 26n);
  assert.equal(JSON.stringify({nullifier:value}), JSON.stringify({nullifier:hex}));
}
const standalone = await loadNullifier('@worldcoin/idkit/standalone');
for (const name of ['openRequest', 'openInviteCodeRequest', 'openSession'])
  assert.equal(typeof standalone[name], 'function');
const core = CORE_IMPORT;
const hooks = HOOKS_IMPORT;
if (hooks) { assert.equal(typeof hooks.useIDKitRequest, 'function'); assert.equal(hooks.configureIDKitRuntime, core.configureIDKitRuntime); }
assert.equal(core.hashSignal('hello'), '0x001c8aff950685c2ed4bc3174f3472287b56d9517b9c948127319a09a7a36dea');
const signature = core.signRequest({signingKeyHex:'ab'.repeat(32), action:'test'});
assert.match(signature.sig, /^0x[0-9a-f]{130}$/);
assert.equal(globalThis.crypto, undefined, 'Node fallback must not mutate the global');
const config = {app_id:'app_staging_test',action:'test',allow_legacy_proofs:false,rp_context:{rp_id:'rp_1234567890abcdef',nonce:'0x'+'00'.repeat(31)+'01',created_at:1,expires_at:2,signature:'0x'+'00'.repeat(64)+'1b'}};
let postCount=0;
core.configureIDKitRuntime({fetch:async (url,init)=>{
 if(init?.method === 'POST'){postCount++;const body=JSON.parse(init.body);assert.ok(body.iv && body.payload);return {ok:true,status:200,json:async()=>({request_id:body.request_id??'test-request'})};}
 return {ok:true,status:200,json:async()=>({status:'initialized'})};
}});
const request=await core.IDKit.request(config).preset(core.proofOfHuman());
assert.equal(request.getDebugReport().request_payload.package_version, EXPECTED_VERSION);
assert.equal(request.getDebugReport().request_payload.package_name, EXPECTED_NAMESPACE);
assert.match(request.connectorURI,/^https:\\/\\/world.org\\/verify\\?t=wld/);
assert.equal((await request.pollOnce()).type,'waiting_for_connection');
const invite=await core.IDKit.requestWithInviteCode(config).preset(core.proofOfHuman());
assert.match(invite.connectorURI,/&c=[A-Z0-9]{6}&a=app_staging_test$/);
assert.equal(typeof invite.expiresAt,'number');
assert.equal(postCount,2);
const browserCore = await loadNullifier('@worldcoin/idkit-core/browser');
assert.equal(browserCore.configureIDKitRuntime, core.configureIDKitRuntime);
for (const sdk of [core, browserCore]) {
 for (const [bridge_url, app_id, origin] of [
   ['HTTPS://bridge.example/', 'app_test', 'https://bridge.example'],
   ['https://bridge.example./', 'app_test', 'https://bridge.example.'],
   ['https://bücher.example', 'app_test', 'https://xn--bcher-kva.example'],
   ['https://192.168.1.2', 'app_test', 'https://192.168.1.2'],
   ['http://127.1:3000', 'app_staging_test', 'http://127.0.0.1:3000'],
 ]) {
   const endpoints = [];
   sdk.configureIDKitRuntime({fetch: async (url, init) => {
     endpoints.push(url);
     return new Response(JSON.stringify(init?.method === 'POST'
       ? {request_id: 'id with spaces🌍'}
       : {status: 'initialized'}));
   }});
   const custom = await sdk.IDKit.request({...config, app_id, bridge_url}).preset(sdk.proofOfHuman());
   assert.equal((await custom.pollOnce()).type, 'waiting_for_connection');
   assert.deepEqual(endpoints, [origin + '/request', origin + '/response/id%20with%20spaces%F0%9F%8C%8D']);
 }
 for (const [bridge_url, error] of [
   ['http://bridge.example', /must use HTTPS/],
   ['https://bridge.example:8443', /default port/],
   ['https://bridge.example/path', /must not have a path/],
   ['https://bridge.example?', /query parameters/],
   ['https://bridge.example#', /fragment/],
 ]) {
   await assert.rejects(sdk.IDKit.request({...config, bridge_url}).preset(sdk.proofOfHuman()), error);
 }
}
console.log('Packed FORMAT core/hooks: import, hashing, signing, custom bridge and invite PASS');
`;
writeFileSync(
  join(scratch, "smoke.cjs"),
  `(async()=>{${body.replace("NULLIFIER_IMPORT", "require").replace("CORE_IMPORT", "require('@worldcoin/idkit-core')").replace("HOOKS_IMPORT", "require('@worldcoin/idkit/hooks')").replace("EXPECTED_VERSION", JSON.stringify(candidate.manifest.packages.core.version)).replace("EXPECTED_NAMESPACE", JSON.stringify("idkit_js_core")).replace("FORMAT", "CommonJS")}})().catch(e=>{console.error(e);process.exitCode=1});`,
);
writeFileSync(
  join(scratch, "smoke.mjs"),
  `import {createRequire} from 'node:module';const require=createRequire(import.meta.url);\n${body.replace("NULLIFIER_IMPORT", "(specifier) => import(specifier)").replace("CORE_IMPORT", "await import('@worldcoin/idkit-core')").replace("HOOKS_IMPORT", "await import('@worldcoin/idkit/hooks')").replace("EXPECTED_VERSION", JSON.stringify(candidate.manifest.packages.core.version)).replace("EXPECTED_NAMESPACE", JSON.stringify("idkit_js_core")).replace("FORMAT", "ESM")}`,
);
writeFileSync(
  join(scratch, "smoke-native.mjs"),
  `
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {randomFillSync} from 'node:crypto';
const require = createRequire(import.meta.url);
const esm = await import('@worldcoin/idkit-core');
const cjs = require('@worldcoin/idkit-core');
const hooks = await import('@worldcoin/idkit/hooks');
assert.equal(esm.configureIDKitRuntime, cjs.configureIDKitRuntime);
assert.equal(esm.configureIDKitRuntime, hooks.configureIDKitRuntime);
assert.equal(esm.configureIDKitRuntime, require('@worldcoin/idkit/hooks').configureIDKitRuntime);
let creates=0;
esm.configureIDKitRuntime({getRandomValues:randomFillSync,fetch:async (_url,init)=>{
  assert.equal(init.method,'POST'); assert.ok(init.signal); creates++;
  return {ok:true,status:200,json:async()=>({request_id:'mixed-import'})};
}});
await cjs.IDKit.request({app_id:'app_staging_test',action:'test',allow_legacy_proofs:false,rp_context:{rp_id:'rp_1234567890abcdef',nonce:'0x'+'00'.repeat(31)+'01',created_at:1,expires_at:2,signature:'0x'+'00'.repeat(64)+'1b'}}).preset(cjs.proofOfHuman());
assert.equal(creates,1);
console.log('Packed ' + (process.execArgv.includes('--conditions=react-native') ? 'React Native' : 'Node') + ' condition: mixed ESM/CommonJS core/hooks share configured runtime PASS');
`,
);
run(
  process.execPath,
  ["--conditions=react-native", "smoke-native.mjs"],
  scratch,
);
run(process.execPath, ["smoke-native.mjs"], scratch);
run(process.execPath, ["smoke.cjs"], scratch);
run(process.execPath, ["smoke.mjs"], scratch);
console.log(`Packed consumer retained for other Node versions: ${scratch}`);
