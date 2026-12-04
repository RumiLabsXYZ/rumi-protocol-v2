#!/usr/bin/env python3
"""Execute one allocated frontend layout build and close only its process group."""
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess as sp
import sys
import time

def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()

def git(cwd, *args):
    return sp.check_output(['git', '-C', str(cwd), *args], text=True).strip()

def census():
    rows = sp.check_output(['ps', '-axo', 'pid=,pgid=,rss=,command='], text=True, timeout=5)
    return [(int(pid), int(pg), int(rss), cmd) for pid, pg, rss, cmd in
            (line.strip().split(None, 3) for line in rows.splitlines() if line.strip())]

def run():
    allocation = Path(sys.argv[1])
    assert digest(allocation) == sys.argv[2], 'allocation digest mismatch'
    cfg = json.loads(allocation.read_text())
    source = Path(cfg['sourceCheckout'])
    prefix = Path(cfg['oneUsePrefix'])
    preflight_only = '--preflight-only' in sys.argv
    states = ('PREPARED_NOT_ISSUED', 'ISSUED_NOT_STARTED') if preflight_only else ('ISSUED_NOT_STARTED',)
    assert cfg['state'] in states and cfg['resource'] == 'LOCAL'
    assert cfg['runtimeCommand'] == ['npm', 'run', 'build', '--workspace=src/vault_frontend']
    assert cfg['environment'] == {'GOMAXPROCS': '1', 'DFX_NETWORK': 'ic', 'NODE_ENV': 'production', 'npm_config_offline': 'true'}
    assert sp.check_output(['node', '--version'], text=True).strip() == 'v24.13.1'
    assert sp.check_output(['npm', '--version'], text=True).strip() == '11.8.0'
    assert git(source, 'rev-parse', 'HEAD') == cfg['sourceHead']
    assert git(source, 'rev-parse', 'HEAD^{tree}') == cfg['sourceTree']
    def check_source():
        assert not git(source, 'status', '--porcelain', '--untracked-files=no'), 'tracked source changed'
        for row in cfg['sourcePins']:
            assert digest(source / row['path']) == row['sha256'], row['path']
    check_source()
    assert digest(__file__) == cfg['runnerSha256']
    assert not list(prefix.parent.glob(prefix.name + '-START*'))
    assert not any(os.environ.get(k) for k in ['RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_INCREMENTAL', 'CARGO_PROFILE_DEV_DEBUG', 'CARGO_PROFILE_TEST_DEBUG'])
    groups = set()
    baseline = census()
    baseline_ids = {row[1] for row in baseline}
    assert not any(re.search(r'(^|/)(cargo|rustc|wasm-opt|ic-wasm|svelte-check|vitest)( |$)', row[3])
                   for row in baseline), 'background compiler or validation process present'
    disk = shutil.disk_usage(source).free
    limits = cfg['limits']
    assert disk >= limits['minimumFreeBytes'] + limits['maximumPhysicalGrowthBytes']
    if preflight_only:
        print(json.dumps({'freeBytes': disk, 'trackedClean': True, 'noChildStarted': True}))
        return
    assert dt.datetime.now(dt.timezone.utc) < dt.datetime.fromisoformat(cfg['startBefore'].replace('Z', '+00:00'))
    marker = Path(str(prefix) + '-START.json')
    log = Path(str(prefix) + '.log')
    result = Path(str(prefix) + '-RESULT.json')
    with marker.open('x') as stream:
        json.dump({'allocation': cfg['allocationId'], 'when': dt.datetime.now(dt.timezone.utc).isoformat()}, stream)
        stream.flush()
        os.fsync(stream.fileno())
    env = dict(os.environ, **cfg['environment'])
    start = time.monotonic()
    closure_at = start + limits['totalSecondsIncludingClosure']
    high_rss = 0
    high_growth = 0
    child = None
    caught = None

    def observe():
        return [row for row in census() if row[1] in groups]

    def sample():
        nonlocal high_rss, high_growth
        check_source()
        rss = sum(row[2] for row in observe()) * 1024
        free = shutil.disk_usage(source).free
        high_rss = max(high_rss, rss)
        high_growth = max(high_growth, disk - free)
        assert free >= limits['minimumFreeBytes'] and high_growth <= limits['maximumPhysicalGrowthBytes'], 'disk limit'
        assert high_rss <= limits['maximumOwnedRssBytes'], 'owned RSS limit'
        assert log.stat().st_size <= limits['maximumLogBytes'], 'log limit'

    interrupted = None

    def request_stop(received, _frame):
        nonlocal interrupted
        if interrupted is None:
            interrupted = received

    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, request_stop)
    try:
        with log.open('xb') as stream:
            assert interrupted is None, 'runner interrupted before spawn'
            child = sp.Popen(cfg['runtimeCommand'], cwd=source, env=env, stdout=stream,
                             stderr=sp.STDOUT, start_new_session=True)
            groups.add(child.pid)
            while child.poll() is None:
                assert interrupted is None, 'runner interrupted'
                sample()
                assert time.monotonic() < closure_at - limits['closureSeconds'], 'runtime deadline'
                time.sleep(0.5)
            sample()
    except BaseException as exc:
        caught = repr(exc)
    finally:
        for sig, window in ((signal.SIGTERM, 8), (signal.SIGKILL, 8)):
            stop_at = min(time.monotonic() + window, closure_at)
            while True:
                try:
                    live = {row[1] for row in observe()}
                except Exception as exc:
                    caught = caught or repr(exc)
                    live = groups.copy()
                if not live or time.monotonic() >= stop_at:
                    break
                for pg in live:
                    try:
                        os.killpg(pg, sig)
                    except ProcessLookupError:
                        pass
                    except OSError as exc:
                        caught = caught or repr(exc)
                if child is not None:
                    child.poll()
                time.sleep(0.5)
        try:
            remaining = [row[:2] for row in observe()]
        except Exception as exc:
            caught = caught or repr(exc)
            remaining = ['census unavailable']
        if child is not None:
            child.poll()

    output = log.read_text(errors='replace') if log.exists() else ''
    matches = re.findall(r'Wrote site to \"dist\"', output)
    native = child.returncode if child else None
    status = git(source, 'status', '--porcelain', '--untracked-files=no')
    if interrupted is not None:
        caught = caught or f'runner interrupted by signal {interrupted}'
    outcome = not caught and not remaining and native == 0 and len(matches) >= 1 and 'Verified Internet Identity and custom-domain assets in frontend build.' in output and not status
    with result.open('x') as stream:
        json.dump({'pass': outcome, 'allocationId': cfg['allocationId'], 'native': native,
                   'ownedGroups': sorted(groups), 'remaining': remaining,
                   'failure': caught, 'buildMarkerCount': len(matches),
                   'trackedClean': not status, 'seconds': time.monotonic() - start,
                   'ownedRssBytes': high_rss, 'physicalGrowthBytes': high_growth,
                   'logSHA256': digest(log) if log.exists() else None}, stream, indent=2)
    print(result.read_text())
    return 0 if outcome else 1

if __name__ == '__main__':
    sys.exit(run())
