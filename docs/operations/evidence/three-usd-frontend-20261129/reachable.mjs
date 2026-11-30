import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
const dist = new URL('./frozen-dist/', import.meta.url).pathname;
export function reachableRoute(route) {
 const source=key=>fs.readFileSync(path.join(dist,key),'utf8');
 const entry='/'+source('/index.html').match(/(_app\/immutable\/entry\/app\.[^"']+\.js)/)[1];
 const manifest=source(entry);
 const start=manifest.indexOf(JSON.stringify(route)+':[');assert.ok(start>=0,route+' absent from route manifest');
 const num=manifest.slice(start).match(/^"[^"]+":\[(\d+)/)[1];
 const name=[...manifest.matchAll(/\.\.\/nodes\/(\d+\.[\w-]+\.js)/g)].find(m=>m[1].startsWith(num+'.'));
 assert.ok(name,route+' route node absent');
 const node='/_app/immutable/nodes/'+name[1];
 const pending=[node];const seen=new Set();
 while(pending.length){
  const key=pending.pop();if(seen.has(key))continue;seen.add(key);
  for(const m of source(key).matchAll(/["']((?:\.\.\/|\.\/)(?:chunks\/)?[-\w.]+\.js)["']/g)){
   const child=path.posix.resolve(path.posix.dirname(key),m[1]);if(child.startsWith('/_app/immutable/chunks/'))pending.push(child);
  }
 }
 return seen;
}
