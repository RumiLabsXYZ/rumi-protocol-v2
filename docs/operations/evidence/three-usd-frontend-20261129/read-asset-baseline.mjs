// Read-only preparation. No identity, upload, batch or mutation method is called.
import fs from 'node:fs';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
import { Actor, HttpAgent, CanisterStatus } from '@dfinity/agent';
import { Principal } from '@dfinity/principal';
import { idlFactory } from './frontend-live-idl.mjs';
const target = 'tcfua-yaaaa-aaaap-qrd7q-cai';
const agent = new HttpAgent({ host: 'https://icp-api.io' });
const actor = Actor.createActor(idlFactory, { agent, canisterId: target });
const sha = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const canonical = value => JSON.stringify(value, (_key, item) => item && typeof item === 'object' && !Array.isArray(item)
  ? Object.fromEntries(Object.entries(item).sort(([a], [b]) => a.localeCompare(b))) : item);
async function inventory() {
  const assets = [];
  for (let start = 0; ; ) {
    assert.ok(start <= 20_000, 'Inventory exceeds preparation bound');
    const page = await actor.list({ start: [BigInt(start)], length: [250n] });
    for (const asset of page) assets.push({
      key: asset.key, content_type: asset.content_type,
      max_age: asset.max_age.length ? asset.max_age[0].toString() : null,
      headers: asset.headers.length ? asset.headers[0] : null,
      allow_raw_access: asset.allow_raw_access.length ? asset.allow_raw_access[0] : null,
      is_aliased: asset.is_aliased.length ? asset.is_aliased[0] : null,
      encodings: asset.encodings.map(encoding => ({
        content_encoding: encoding.content_encoding, length: encoding.length.toString(),
        modified: encoding.modified.toString(),
        sha256: encoding.sha256.length ? Buffer.from(encoding.sha256[0]).toString('hex') : null,
      })).sort((a, b) => a.content_encoding.localeCompare(b.content_encoding)),
    });
    if (!page.length) break;
    start += page.length;
  }
  assets.sort((a, b) => a.key.localeCompare(b.key));
  assert.equal(new Set(assets.map(asset => asset.key)).size, assets.length, 'Duplicate inventory keys');
  return assets;
}
const started = new Date().toISOString();
const first = await inventory(), second = await inventory();
assert.equal(canonical(first), canonical(second), 'Inventory changed during preparation; do not plan against it');
const metadata = await CanisterStatus.request({ agent, canisterId: Principal.fromText(target), paths: ['module_hash', 'controllers'] });
const module = metadata.get('module_hash'), controllers = metadata.get('controllers');
assert.ok(module && controllers?.length, 'Certified asset canister metadata unavailable');
const served = [];
for (const pathname of ['/', '/_app/version.json', '/.well-known/ic-architecture', '/.well-known/ii-derivation-origin']) {
  const response = await fetch(`https://app.rumiprotocol.com${pathname}`, { redirect: 'error' });
  assert.equal(response.status, 200, pathname);
  const bytes = Buffer.from(await response.arrayBuffer());
  const relative = pathname === '/' ? 'served-index.html' : `served-${pathname.split('/').at(-1)}`;
  fs.writeFileSync(new URL(relative, import.meta.url), bytes);
  served.push({ path: pathname, status: response.status, bytes: bytes.length, sha256: sha(bytes) });
}
const report = {
  target, capturedAt: new Date().toISOString(), started, readOnly: true,
  stableDoubleRead: true, certificateVerifiedByAgent: true,
  moduleHash: typeof module === 'string' ? module : Buffer.from(module).toString('hex'),
  controllers: controllers.map(controller => controller.toText()), assets: first, served,
};
fs.writeFileSync(new URL('inventory-before.json', import.meta.url), JSON.stringify(report, null, 2) + '\n');
console.log(JSON.stringify({ target, assets: first.length, encodings: first.reduce((sum, asset) => sum + asset.encodings.length, 0), moduleHash: report.moduleHash, served, readOnly: true }));
