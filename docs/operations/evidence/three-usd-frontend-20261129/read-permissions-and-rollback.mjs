// Semantic read-only updates list existing permissions; all remaining calls are queries.
// No signer, token transfer, upload, batch, activation or permission mutation.
import fs from 'node:fs';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
import { Actor, HttpAgent } from '@dfinity/agent';
import { idlFactory } from './frontend-live-idl.mjs';
const sha = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const baseline = JSON.parse(fs.readFileSync(new URL('inventory-before.json', import.meta.url)));
const actor = Actor.createActor(idlFactory, { agent: new HttpAgent({ host: 'https://icp-api.io' }), canisterId: baseline.target });
const permissions = {};
for (const role of ['Commit', 'Prepare', 'ManagePermissions']) {
  permissions[role] = (await actor.list_permitted({ permission: { [role]: null } })).map(principal => principal.toText());
}
const directory = new URL('rollback-entry/', import.meta.url);
fs.mkdirSync(directory, { mode: 0o700 });
const rows = [];
for (const key of ['/index.html', '/_app/version.json']) {
  const asset = baseline.assets.find(asset => asset.key === key);
  assert.ok(asset);
  for (const encoding of asset.encodings) {
    const reply = await actor.get({ key, accept_encodings: [encoding.content_encoding] });
    assert.equal(reply.content_encoding, encoding.content_encoding);
    const chunks = [Buffer.from(reply.content)];
    let length = chunks[0].length;
    for (let index = 1n; BigInt(length) < reply.total_length; index++) {
      const next = Buffer.from((await actor.get_chunk({ key, content_encoding: encoding.content_encoding, index, sha256: reply.sha256 })).content);
      assert.ok(next.length); chunks.push(next); length += next.length;
    }
    const bytes = Buffer.concat(chunks);
    assert.equal(BigInt(bytes.length), reply.total_length);
    assert.equal(sha(bytes), encoding.sha256, 'Entry changed after baseline; reprepare before approval');
    const file = sha(key + '\0' + encoding.content_encoding) + '.bin';
    fs.writeFileSync(new URL(file, directory), bytes, { mode: 0o400, flag: 'wx' });
    rows.push({ key, encoding: encoding.content_encoding, file: 'rollback-entry/' + file, bytes: bytes.length, sha256: encoding.sha256 });
  }
}
const report = { capturedAt: new Date().toISOString(), target: baseline.target, semanticReadOnly: true, anonymousCaller: true, permissionChanges: 0, permissions, controllersFromCertifiedBaseline: baseline.controllers };
fs.writeFileSync(new URL('permissions-before.json', import.meta.url), JSON.stringify(report, null, 2) + '\n', { flag: 'wx' });
fs.writeFileSync(new URL('rollback-entry-manifest.json', import.meta.url), JSON.stringify({ target: baseline.target, sourceVersion: '1795899335500', activationHeld: true, restorationOnlyAfterSeparatelyApprovedExecution: true, sets: rows, deletes: 0, unsets: 0, propertyChanges: 0 }, null, 2) + '\n', { flag: 'wx' });
console.log(JSON.stringify({ target: baseline.target, permissionRolesRead: Object.keys(permissions), rollbackKeys: 2, rollbackEncodings: rows.length, uploads: 0, activations: 0, permissionChanges: 0 }));
