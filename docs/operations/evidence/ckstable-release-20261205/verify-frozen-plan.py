import json,hashlib,re,datetime,subprocess
from pathlib import Path
r=Path(__file__).parent; f=r/'frozen-dist'; w=Path('/private/tmp/rumi-ckstable-repay-max-20261204')
sha=lambda p:hashlib.sha256(p.read_bytes()).hexdigest()
a=json.loads((r/'artifact-manifest.json').read_text());d=json.loads((r/'dispatch-manifest.json').read_text());old=json.loads((r/'inventory-before.json').read_text());now=json.loads((r/'baseline-after-build/inventory-before.json').read_text());rollback=json.loads((r/'rollback-before.json').read_text());pres=json.loads((r/'source-preservation.json').read_text())
assert d['artifactManifestSha256']==sha(r/'artifact-manifest.json')
assert d['baselineInventorySha256']==sha(r/'inventory-before.json')
assert old['assets']==now['assets'] and old['served']==now['served'] and old['controllers']==now['controllers'] and old['moduleHash']==now['moduleHash']
files={x['path']:x for x in a['files']};assert len(files)==len(a['files'])
assert {str(p.relative_to(f)) for p in f.rglob('*') if p.is_file()}==set(files)
for p,row in files.items():assert sha(f/p)==row['sha256'] and (f/p).stat().st_size==row['bytes'],p
for section,source in [('swapPaths',pres['currentServedSource']),('ckStablePaths','2ae94c81bd524b87fff6dc55aca8b6b7cf258d52')]:
 for x in pres[section]:
  assert sha(w/x['path'])==x['sha256'];b=subprocess.check_output(['git','-C',str(w),'show',source+':'+x['path']]);assert hashlib.sha256(b).hexdigest()==x['sha256']
assets={x['key']:x for x in old['assets']};creates=d['phases']['stage']['creates'];assert len(creates)==len({x['key'] for x in creates})==86
for x in creates:assert x['key'] not in assets and x['key'].startswith('/_app/immutable/')
allsets=[x for phase in d['phases'].values() for x in phase['sets']];assert len({(x['key'],x['encoding']) for x in allsets})==len(allsets)==264
for x in allsets:assert x['sha256']==files[x['file']]['sha256'] and x['bytes']==files[x['file']]['bytes']
assert set(x['key'] for x in d['phases']['activate']['sets'])=={'/index.html','/_app/version.json'}
assert len(d['phases']['stage']['sets'])==258 and len(d['phases']['activate']['sets'])==6
for phase in d['phases'].values():
 grouped=[(x['key'],x['encoding']) for g in phase['chunkGroups'] for x in g['sets']];assert sorted(grouped)==sorted((x['key'],x['encoding']) for x in phase['sets'])
 for g in phase['chunkGroups']:assert g['rawBytes']==sum(x['bytes'] for x in g['sets']) and g['encodedArgumentBytesAtBatch0']<1800000
for x in rollback['encodings']:assert sha(r/x['file'])==x['sha256'] and (r/x['file']).stat().st_size==x['bytes']
assert sum(x['bytes'] for x in rollback['encodings'])==5786
# Statically bind route loader and relative module imports; no browser or business-logic rerun.
entry=next((f/'_app/immutable/entry').glob('app.*.js')); et=entry.read_text();assert '"/vaults":[61]' in et and '"/swap":[57]' in et
imports=[]
for p in f.rglob('*.js'):
 for rel in re.findall(r'(?:from|import\()\s*[\"\'](\.[^\"\']+\.js)[\"\']',p.read_text()):
  target=(p.parent/rel).resolve();assert target.is_file(),(p,rel);assert target.is_relative_to(f.resolve());imports.append((str(p.relative_to(f)),rel))
repay=next(p for p in f.rglob('*.js') if 'const n=r-2n*t;' in p.read_text());rt=repay.read_text();assert 'return n*g/(g+f)*100n' in rt and 'padStart(6,"0")' in rt
swap=next((f/'_app/immutable/nodes').glob('57.*.js'));st=swap.read_text();assert 'X<100000n' in st and 'grossOutput+C.swapFeeOutput' in st and '100000000n/q' in st
assert any('/'+str(repay.relative_to(f))==x['key'] for x in allsets)
assert any('/'+str(swap.relative_to(f))==x['key'] for x in allsets)
result={'checkedAt':datetime.datetime.now(datetime.timezone.utc).isoformat(),'pass':True,'source':a['source'],'version':a['version'],'allPhysicalFiles':len(files),'relativeModuleReferences':len(imports),'stageSets':258,'activationSets':6,'newKeys':86,'rollbackPayloads':6,'baselineUnchangedAfterBuild':True,'baselineCaptureAt':now['capturedAt'],'sourceMatchesTestedCkStableFiles':6,'sourceMatchesServedSwapFiles':6,'repayCompiledModule':str(repay.relative_to(f)),'repayCompiledSHA256':sha(repay),'swapCompiledModule':str(swap.relative_to(f)),'swapCompiledSHA256':sha(swap),'artifactManifestSHA256':sha(r/'artifact-manifest.json'),'dispatchSHA256':sha(r/'dispatch-manifest.json'),'runtimeTestsRepeated':0,'uploads':0,'activations':0,'limitations':['Static artifact bindings do not establish a live wallet repayment.','Prior full typecheck has 34 inherited errors and 67 warnings; not green.']}
(r/'frozen-verification.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result))
