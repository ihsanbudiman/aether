#!/usr/bin/env python3
"""Sample a Linux desktop client's process tree, without reading workspace data."""

import argparse
import csv
import json
import sqlite3
import os
from pathlib import Path
import signal
import statistics
import subprocess
import tempfile
import time


FIELDS = ('Pss', 'Private_Clean', 'Private_Dirty', 'Rss', 'SwapPss')


def tree(root):
    pending = [root]
    seen = set()
    while pending:
        pid = pending.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for children in Path(f'/proc/{pid}/task').glob('*/children'):
            pending.extend(map(int, children.read_text().split()))
    return seen


def sample(root):
    # A short-lived Electron helper may exit while reading /proc. Never
    # silently report a partial tree as a low memory measurement.
    for _ in range(5):
        try:
            pids = tree(root)
            totals = dict.fromkeys(FIELDS, 0)
            for pid in pids:
                lines = Path(f'/proc/{pid}/smaps_rollup').read_text().splitlines()
                values = {k[:-1]: int(v) for k, v, *_ in map(str.split, lines)
                          if k[:-1] in totals}
                for key in totals:
                    totals[key] += values[key]
            if tree(root) == pids:
                private = totals['Private_Clean'] + totals['Private_Dirty']
                return (len(pids), totals['Pss'], private, totals['Rss'], totals['SwapPss'])
        except (FileNotFoundError, ProcessLookupError):
            if not Path(f'/proc/{root}').exists():
                break
    raise SystemExit('Client exited or process tree did not stabilize; check the root PID.')


def measure(args, pid):
    time.sleep(args.warmup)
    start = time.monotonic()
    rows = []
    for i in range(args.samples):
        time.sleep(max(0, start + i * args.interval - time.monotonic()))
        values = sample(pid)
        rows.append((args.label, pid, round(time.monotonic() - start, 3), *values))
    with args.output.open('w', newline='') as out:
        writer = csv.writer(out)
        writer.writerow(('label', 'pid', 'elapsed_s', 'processes', 'pss_kib',
                         'private_kib', 'rss_kib', 'swap_pss_kib'))
        writer.writerows(rows)
    print(f'{args.label}: {len(rows)} samples, {rows[-1][3]} processes at end; {args.output}')
    for i, name in enumerate(('PSS', 'Private', 'RSS', 'SwapPSS'), 4):
        mib = [row[i] / 1024 for row in rows]
        print(f'{name:8} median {statistics.median(mib):8.1f} MiB   sampled peak {max(mib):8.1f} MiB')


def seed_tabs(directory, count):
    # Hold the collection size constant to isolate the cost of open tabs.
    directory.mkdir()
    requests = [dict(id=f'bench-{i}', name=f'Request {i:03}', folder='Benchmark',
                     method='GET', url=f'http://127.0.0.1/items/{i}') for i in range(1, 101)]
    tabs = [r['id'] for r in requests[:count]]
    snapshot = dict(requests=requests, folders=['Benchmark'], tabs=tabs, active=tabs[-1])
    with sqlite3.connect(directory / 'workspace.sqlite3') as db:
        db.execute('CREATE TABLE workspace (id INTEGER PRIMARY KEY, snapshot TEXT NOT NULL)')
        db.execute('PRAGMA user_version=1')
        db.execute('INSERT INTO workspace VALUES (1, ?)', (json.dumps(snapshot),))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('label')
    parser.add_argument('output', type=Path)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument('--pid', type=int, help='observe an existing root PID without closing it')
    source.add_argument('--launch', help='launch an executable with a temporary profile, then close it')
    parser.add_argument('--samples', type=int, default=30)
    parser.add_argument('--interval', type=float, default=1, help='seconds between samples')
    parser.add_argument('--warmup', type=float, default=15, help='seconds before sampling')
    parser.add_argument('--tabs', type=int, help='Aether launch only: reopen 1–100 of 100 synthetic GET requests')
    args = parser.parse_args()
    if args.tabs is not None and (not args.launch or not 1 <= args.tabs <= 100):
        parser.error('--tabs requires --launch and a count from 1 to 100')
    if args.samples < 1 or args.interval <= 0 or args.warmup < 0:
        parser.error('samples and interval must be positive; warmup must be nonnegative')
    if args.pid is not None:
        return measure(args, args.pid)
    with tempfile.TemporaryDirectory(prefix='aether-bench-') as home:
        env = dict(os.environ, HOME=home, XDG_CONFIG_HOME=home + '/config',
                   XDG_DATA_HOME=home + '/data', XDG_CACHE_HOME=home + '/cache',
                   XDG_STATE_HOME=home + '/state', RUNE_API_DATA_DIR=home + '/workspace')
        if args.tabs is not None:
            seed_tabs(Path(env['RUNE_API_DATA_DIR']), args.tabs)
        with subprocess.Popen([args.launch], env=env, start_new_session=True) as client:
            try:
                measure(args, client.pid)
            finally:
                if client.poll() is None:
                    os.killpg(client.pid, signal.SIGTERM)
                    try:
                        client.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        os.killpg(client.pid, signal.SIGKILL)


if __name__ == '__main__':
    main()
