// Offline Candid shape/size evidence only. No actor, signer or remote call.
import fs from 'node:fs';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { IDL } from '@dfinity/candid';
import { idlFactory } from './frontend-live-idl.mjs';
const types = new Map(idlFactory({ IDL })._fields);
const read = name => JSON.parse(fs.readFileSync(new URL(name, import.meta.url)));
const sha = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const optional = value => value === null ? [] : [value];
const plan = read('dispatch-manifest.json');
const rows = [];
for (const phase of ['stage', 'activate', 'rollback']) {
  const selected = phase === 'rollback' ? { creates: [], sets: read('rollback-entry-manifest.json').sets } : plan.phases[phase];
  const creates = selected.creates.map(({ key, properties }) => ({ CreateAsset: {
    key, content_type: properties.content_type, headers: optional(properties.headers),
    allow_raw_access: optional(properties.allow_raw_access),
    enable_aliasing: optional(properties.is_aliased),
    max_age: properties.max_age === null ? [] : [BigInt(properties.max_age)],
  } }));
  const sets = selected.sets.map((row, index) => ({ SetAssetContent: {
    key: row.key, content_encoding: row.encoding, chunk_ids: [BigInt(index)],
    sha256: [Buffer.from(row.sha256, 'hex')], last_chunk: [],
  } }));
  const bytes = IDL.encode(types.get('commit_batch').argTypes, [{ batch_id: 0n, operations: [...creates, ...sets] }]);
  assert.ok(bytes.byteLength < 1_800_000, 'Commit preview exceeds bounded ingress size');
  const decoded = IDL.decode(types.get('commit_batch').argTypes, bytes)[0];
  assert.equal(decoded.operations.length, creates.length + sets.length);
  const file = `commit-${phase}.preview.bin`;
  fs.writeFileSync(new URL(file, import.meta.url), Buffer.from(bytes), { flag: 'wx' });
  rows.push({ phase, file, createAssetOperations: creates.length, setAssetContentOperations: sets.length, operations: creates.length + sets.length, encodedBytesAtBatch0: bytes.byteLength, sha256: sha(bytes), syntheticBatchId: '0', syntheticChunkIds: true });
}
const report = { previewOnly: true, executableAuthorization: false, actualReturnedBatchAndChunkIdsMustBeBoundToApprovedSha256Rows: true, allowedVariants: ['CreateAsset', 'SetAssetContent'], forbiddenVariants: ['DeleteAsset', 'UnsetAssetContent', 'SetAssetProperties', 'Clear'], rows, remoteCalls: 0 };
fs.writeFileSync(new URL('operation-previews.json', import.meta.url), JSON.stringify(report, null, 2) + '\n', { flag: 'wx' });
console.log(JSON.stringify(report));
