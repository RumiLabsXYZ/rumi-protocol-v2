// Offline successor of the retained XRP receipt planner. This program cannot
// upload: it imports no agent, identity, actor or publication executor.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { gunzipSync, brotliDecompressSync } from 'node:zlib';
import { IDL } from '@dfinity/candid';
import { idlFactory } from './frontend-live-idl.mjs';

const here = path.dirname(new URL(import.meta.url).pathname);
const work = '/private/tmp/rumi-ckstable-repay-max-20261204';
const source = 'fb8fd989e60e2bcf9198d0ad07c58d742d028e6d';
const dist = path.join(work, 'src/vault_frontend/dist');
const frozen = path.join(here, 'frozen-dist');
const sha = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const canonical = value => JSON.stringify(value, (_key, item) => item && typeof item === 'object' && !Array.isArray(item)
  ? Object.fromEntries(Object.entries(item).sort(([a], [b]) => a.localeCompare(b))) : item);
const git = (...args) => execFileSync('git', args, { cwd: work, encoding: 'utf8' }).trim();
const save = (file, value) => fs.writeFileSync(path.join(here, file), JSON.stringify(value, null, 2) + '\n', { flag: 'wx' });
assert.equal(git('rev-parse', 'HEAD'), source, 'Source changed before artifact freeze');
assert.equal(git('diff', '--name-only', source, '--', 'src/vault_frontend', 'scripts', 'package.json', 'package-lock.json', 'src/declarations'), '', 'Dirty build inputs');
assert.ok(!fs.existsSync(frozen), 'Never overwrite a frozen artifact');
fs.cpSync(dist, frozen, { recursive: true, errorOnExist: true, force: false });
const walk = dir => fs.readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
  const full = path.join(dir, entry.name);
  assert.ok(!entry.isSymbolicLink(), `Artifact contains symlink: ${full}`);
  return entry.isDirectory() ? walk(full) : [full];
});
const physical = walk(frozen).sort().map(full => {
  const data = fs.readFileSync(full);
  fs.chmodSync(full, 0o444);
  return { path: path.relative(frozen, full), bytes: data.length, sha256: sha(data) };
});
const fileMap = new Map(physical.map(file => [file.path, file]));
const read = file => fs.readFileSync(path.join(frozen, file));
const beforeBytes = fs.readFileSync(path.join(here, 'inventory-before.json'));
const before = JSON.parse(beforeBytes);
assert.equal(before.target, 'tcfua-yaaaa-aaaap-qrd7q-cai');
assert.equal(before.stableDoubleRead, true);
const old = new Map(before.assets.map(asset => [asset.key, asset]));
const ignored = physical.filter(file => file.path.startsWith('.ic-assets.') || file.path.endsWith('.DS_Store')).map(file => file.path);
const baseFiles = physical.filter(file => !ignored.includes(file.path) && !file.path.endsWith('.br') && !file.path.endsWith('.gz'));
const properties = asset => Object.fromEntries(Object.entries(asset).filter(([key]) => !['key', 'encodings'].includes(key)));
const templates = new Map();
for (const asset of before.assets.filter(asset => asset.key.startsWith('/_app/immutable/'))) {
  const extension = path.extname(asset.key);
  const choices = templates.get(extension) ?? new Map();
  choices.set(canonical(properties(asset)), properties(asset));
  templates.set(extension, choices);
}
const mutable = new Set(['/index.html', '/_app/version.json']);
const changes = [], creates = [], unchanged = [];
for (const file of baseFiles) {
  const key = '/' + file.path, existing = old.get(key);
  const identity = existing?.encodings.find(encoding => encoding.content_encoding === 'identity');
  if (identity?.sha256 === file.sha256) { unchanged.push(key); continue; }
  if (existing) assert.ok(mutable.has(key), `Unexpected existing content change: ${key}`);
  else {
    assert.ok(key.startsWith('/_app/immutable/'), `Unapproved new nonimmutable asset: ${key}`);
    const choices = templates.get(path.extname(key));
    assert.equal(choices?.size, 1, `Missing or ambiguous existing properties: ${key}`);
    creates.push({ key, properties: [...choices.values()][0] });
  }
  const encodings = [
    { encoding: 'identity', file: file.path },
    { encoding: 'br', file: file.path + '.br' },
    { encoding: 'gzip', file: file.path + '.gz' },
  ].filter(encoding => fileMap.has(encoding.file));
  if (existing) assert.ok(existing.encodings.every(encoding => encodings.some(row => row.encoding === encoding.content_encoding)), `Cannot drop encoding: ${key}`);
  for (const encoding of encodings) {
    const bytes = read(encoding.file), digest = sha(bytes);
    const decoded = encoding.encoding === 'br' ? brotliDecompressSync(bytes) : encoding.encoding === 'gzip' ? gunzipSync(bytes) : bytes;
    assert.equal(sha(decoded), file.sha256, `Compression mismatch: ${key}`);
    if (existing?.encodings.some(row => row.content_encoding === encoding.encoding && row.sha256 === digest)) continue;
    changes.push({ key, encoding: encoding.encoding, file: encoding.file, bytes: bytes.length, sha256: digest, exists: !!existing, phase: existing ? 'activate' : 'stage' });
  }
}
for (const key of mutable) assert.ok(changes.some(change => change.key === key && change.encoding === 'identity'), `Expected new entry/version: ${key}`);
for (const name of ['ic-domains', 'ii-alternative-origins', 'ic-architecture', 'ii-derivation-origin']) {
  const key = '/.well-known/' + name;
  assert.equal(sha(read(key.slice(1))), old.get(key)?.encodings.find(encoding => encoding.content_encoding === 'identity')?.sha256, `Cannot change live auth/discovery: ${key}`);
}
const types = new Map(idlFactory({ IDL })._fields);
const phases = {};
for (const phase of ['stage', 'activate']) {
  const rows = changes.filter(change => change.phase === phase), groups = [];
  for (const row of rows) {
    let group = groups.find(candidate => candidate.rawBytes + row.bytes <= 1_400_000 && !candidate.hashes.has(row.sha256));
    if (!group) { group = { rawBytes: 0, hashes: new Set(), rows: [] }; groups.push(group); }
    group.rawBytes += row.bytes; group.hashes.add(row.sha256); group.rows.push(row);
  }
  phases[phase] = { creates: phase === 'stage' ? creates : [], sets: rows, chunkGroups: groups.map((group, index) => {
    const encodedBytes = IDL.encode(types.get('create_chunks').argTypes, [{ batch_id: 0n, content: group.rows.map(row => read(row.file)) }]).byteLength;
    assert.ok(encodedBytes < 1_800_000, 'Encoded chunk call exceeds preparation bound');
    return { group: index, rawBytes: group.rawBytes, encodedArgumentBytesAtBatch0: encodedBytes, sets: group.rows };
  }) };
}
const actualVersion = JSON.parse(read('_app/version.json')).version;
const declaredFiles = [
  'src/declarations/rumi_protocol_backend/rumi_protocol_backend.did',
  'src/declarations/rumi_protocol_backend/rumi_protocol_backend.did.js',
  'src/declarations/rumi_protocol_backend/rumi_protocol_backend.did.d.ts',
  'src/declarations/rumi_points_season2/rumi_points_season2.did',
  'src/declarations/rumi_points_season2/rumi_points_season2.did.js',
  'src/declarations/rumi_points_season2/rumi_points_season2.did.d.ts',
];
const manifest = {
  schema: 'rumi-ckstable-max-frontend-frozen-artifact-v1', source,
  frontendTree: git('rev-parse', `${source}:src/vault_frontend`),
  backendTree: git('rev-parse', `${source}:src/rumi_protocol_backend`),
  scriptsTree: git('rev-parse', `${source}:scripts`),
  declarationFiles: declaredFiles.map(file => ({ path: file, sha256: sha(fs.readFileSync(path.join(work, file))) })),
  version: actualVersion, target: before.target,
  node: process.version, npm: execFileSync('npm', ['--version'], { encoding: 'utf8' }).trim(),
  lockfileSha256: sha(fs.readFileSync(path.join(work, 'package-lock.json'))),
  ignoredConfigurationFiles: ignored, files: physical,
};
save('artifact-manifest.json', manifest);
const baseKeys = new Set(baseFiles.map(file => '/' + file.path));
const plan = {
  schema: 'rumi-ckstable-max-frontend-preparation-v1', executionHeld: true, remoteCallsPerformed: 0,
  target: before.target, network: 'ic', source, version: actualVersion,
  frontendModuleUnchanged: before.moduleHash,
  baselineInventorySha256: sha(beforeBytes), artifactManifestSha256: sha(fs.readFileSync(path.join(here, 'artifact-manifest.json'))),
  priorServedIndexSha256: before.served.find(row => row.path === '/').sha256,
  newIndexSha256: fileMap.get('index.html').sha256,
  activationKeys: [...mutable], protectedKeys: ['/.well-known/ic-domains', '/.well-known/ii-alternative-origins', '/.well-known/ic-architecture', '/.well-known/ii-derivation-origin'],
  retainedOldKeysAbsentFromBuild: before.assets.filter(asset => !baseKeys.has(asset.key)).map(asset => asset.key),
  preserveAllOldProperties: true, preserveUnplannedEncodings: true,
  unchangedBuildKeys: unchanged, phases,
  summary: {
    buildFiles: physical.length, publishableBaseFiles: baseFiles.length,
    baselineKeys: old.size, baselineEncodings: before.assets.reduce((sum, asset) => sum + asset.encodings.length, 0),
    stagedNewKeys: creates.length, stageEncodingSets: phases.stage.sets.length,
    entryKeys: new Set(phases.activate.sets.map(row => row.key)).size, entryEncodingSets: phases.activate.sets.length,
    projectedFinalKeys: old.size + creates.length,
    projectedFinalEncodings: before.assets.reduce((sum, asset) => sum + asset.encodings.length, 0) + changes.filter(row => !old.get(row.key)?.encodings.some(encoding => encoding.content_encoding === row.encoding)).length,
    uploadBytesIfApproved: changes.reduce((sum, row) => sum + row.bytes, 0),
    chunkCallsIfApproved: phases.stage.chunkGroups.length + phases.activate.chunkGroups.length,
    deletes: 0, unsets: 0, propertyChanges: 0, uploadsPerformed: 0, activationsPerformed: 0,
  },
};
save('dispatch-manifest.json', plan);
console.log(JSON.stringify({ source, version: actualVersion, summary: plan.summary, manifestSha256: sha(fs.readFileSync(path.join(here, 'artifact-manifest.json'))), planSha256: sha(fs.readFileSync(path.join(here, 'dispatch-manifest.json'))) }));
