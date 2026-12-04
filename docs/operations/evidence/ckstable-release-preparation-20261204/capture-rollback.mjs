// Anonymous public reads only: no upload, batch, signer, identity or mutation.
import fs from 'node:fs';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { Actor, HttpAgent } from '@dfinity/agent';
import { idlFactory } from './frontend-live-idl.mjs';
const here = new URL('./', import.meta.url);
const sha = b => crypto.createHash('sha256').update(b).digest('hex');
const baseline = JSON.parse(fs.readFileSync(new URL('inventory-before.json', here)));
const actor = Actor.createActor(idlFactory, {agent:new HttpAgent({host:'https://icp-api.io'}),canisterId:baseline.target});
const publisher = 'fd7h3-mgmok-dmojz-awmxl-k7eqn-37mcv-jjkxp-parnt-ehngl-l2z3m-kae';
fs.mkdirSync(new URL('rollback-entry/',here),{recursive:false});
const rows=[];
for (const key of ['/index.html','/_app/version.json']) {
 const asset=baseline.assets.find(a=>a.key===key);assert.ok(asset);
 for(const encoding of asset.encodings){
  const r=await actor.get({key,accept_encodings:[encoding.content_encoding]});
  assert.equal(r.content_encoding,encoding.content_encoding);
  const chunks=[Buffer.from(r.content)];let length=chunks[0].length;
  for(let i=1n;BigInt(length)<r.total_length;i++){
   const next=Buffer.from((await actor.get_chunk({key,content_encoding:encoding.content_encoding,index:i,sha256:r.sha256})).content);assert.ok(next.length);chunks.push(next);length+=next.length;
  }
  const body=Buffer.concat(chunks);assert.equal(body.length,Number(encoding.length));assert.equal(sha(body),encoding.sha256);
  const file='rollback-entry/'+(key==='/index.html'?'index':'version')+'.'+encoding.content_encoding+'.bin';
  fs.writeFileSync(new URL(file,here),body,{flag:'wx',mode:0o444});
  rows.push({key,encoding:encoding.content_encoding,file,bytes:body.length,sha256:sha(body)});
 }
}
const permissions={};
for(const role of ['Commit','Prepare','ManagePermissions'])permissions[role]=(await actor.list_permitted({permission:{[role]:null}})).map(p=>p.toText()).sort();
assert.ok(permissions.Commit.includes(publisher));assert.ok(permissions.Prepare.includes(publisher));
const out={target:baseline.target,capturedAt:new Date().toISOString(),anonymousReadsOnly:true,baselineInventorySha256:sha(fs.readFileSync(new URL('inventory-before.json',here))),entryKeys:['/index.html','/_app/version.json'],encodings:rows,permissions,publisher,explicitCommit:true,explicitPrepare:true,managePermissions:permissions.ManagePermissions.includes(publisher),rollbackRequiresSeparateBoundedAuthorization:true};
fs.writeFileSync(new URL('rollback-before.json',here),JSON.stringify(out,null,2)+'\n',{flag:'wx'});
console.log(JSON.stringify({rows:rows.length,bytes:rows.reduce((a,r)=>a+r.bytes,0),explicitCommit:true,explicitPrepare:true,mutations:0}));
