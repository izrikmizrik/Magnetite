#!/usr/bin/env python3
"""`/pregen` throughput on Horizon's dedicated server: chunks generated, decorated, lit and saved a second.

Each run starts a fresh server in a scratch folder (the same server.properties as server_bench.py, seed 12345
unless --seed), turns `horizon-pregen` on, runs `pregen start RADIUS square 0 0` from the console and times it
to the `Done.` line. The area is the square of side 2 * (RADIUS / 16) + 1 chunks (docs/pregeneration.md).

    python3 tools/pregen_bench.py --radius 1024 --repeat 2 --out pregen.json

`--env NAME=VALUE` (repeatable) passes settings such as HORIZON_SERIAL_TICK to the server, to compare paths on
the same build. The server binary is HORIZON_BENCH_BIN's (target/release by default), as for server_bench.py.
--region-hash prints a hash of every region file afterwards, to compare two paths' worlds.
"""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import time
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lab  # noqa: E402
import server_bench as sb  # noqa: E402

DONE_PREGEN = r'Done\. '


def chunk_payloads(path):
    """Each stored chunk of a region file, decompressed, by its index in the header.

    The file's own bytes differ between two equal runs: the header keeps write times and the sectors follow
    the order the chunks were saved in. The chunks' contents are what has to match."""
    data = path.read_bytes()
    out = {}
    for index in range(1024):
        entry = int.from_bytes(data[index * 4:index * 4 + 4], 'big')
        offset, sectors = entry >> 8, entry & 0xff
        if not sectors:
            continue
        start = offset * 4096
        length = int.from_bytes(data[start:start + 4], 'big')
        kind, body = data[start + 4], data[start + 5:start + 4 + length]
        if kind == 2:
            body = zlib.decompress(body)
        elif kind == 1:
            body = gzip.decompress(body)
        elif kind != 3:
            body = bytes([kind]) + body  # another codec: compared as stored
        out[index] = body
    return out


def nbt_root(body):
    """The root compound of an uncompressed NBT payload, as nested Python values."""
    pos = 0

    def take(n):
        nonlocal pos
        pos += n
        return body[pos - n:pos]

    def number(n, signed=True):
        return int.from_bytes(take(n), 'big', signed=signed)

    def payload(kind):
        if kind == 1:
            return number(1)
        if kind == 2:
            return number(2)
        if kind == 3:
            return number(4)
        if kind == 4:
            return number(8)
        if kind in (5, 6):  # floats keep their bytes
            return take(4 if kind == 5 else 8)
        if kind == 7:
            return take(number(4))
        if kind == 8:
            return take(number(2, False)).decode('utf-8', 'replace')
        if kind == 9:
            inner, count = number(1), number(4)
            return [payload(inner) for _ in range(count)]
        if kind == 10:
            out = {}
            while (inner := number(1)) != 0:
                name = take(number(2, False)).decode('utf-8', 'replace')
                out[name] = payload(inner)
            return out
        if kind == 11:
            return tuple(number(4) for _ in range(number(4)))
        if kind == 12:
            return tuple(number(8) for _ in range(number(4)))
        raise ValueError(f'NBT tag type {kind}')

    kind = number(1)
    take(number(2, False))
    return payload(kind)


# What a chunk's generation decides, and so what must match between two paths (with and without a GPU, or
# two runs): its blocks, biomes and light, its heightmaps and block entities. Not the save time, the
# scheduled ticks (their delays count from the game time at saving) or the entities' random UUIDs.
GENERATED = ('sections', 'Heightmaps', 'block_entities', 'Status', 'structures')


def region_hashes(directory):
    """SHA-256 of each block region file's chunks (their GENERATED fields, in header order), by path."""
    out = {}
    for path in sorted(directory.rglob('region/*.mca')):
        digest = hashlib.sha256()
        for index, body in sorted(chunk_payloads(path).items()):
            root = nbt_root(body)
            # The game saves block entities in its map's order, which differs between runs.
            if isinstance(root.get('block_entities'), list):
                root['block_entities'].sort(key=lambda e: (e.get('x'), e.get('y'), e.get('z'), repr(e)))
            kept = repr({key: root.get(key) for key in GENERATED}).encode()
            digest.update(index.to_bytes(2, 'big') + kept)
        out[str(path.relative_to(directory)).replace('\\', '/')] = digest.hexdigest()
    return out


def cpu_seconds(pid):
    """CPU seconds the process and its children have used so far, or None without psutil."""
    try:
        import psutil
    except ImportError:
        return None
    try:
        process = psutil.Process(pid)
        total = 0.0
        for p in [process, *process.children(recursive=True)]:
            times = p.cpu_times()
            total += times.user + times.system
        return total
    except psutil.Error:
        return None


def memory_mb(pid):
    """The process and its children's resident memory now and at its peak, in MB (peak where the OS
    keeps one: Windows' peak working set, Linux's VmHWM), or None without psutil."""
    try:
        import psutil
    except ImportError:
        return None
    try:
        process = psutil.Process(pid)
        now = peak = 0
        for p in [process, *process.children(recursive=True)]:
            info = p.memory_info()
            now += info.rss
            peak += getattr(info, 'peak_wset', 0) or vm_hwm(p.pid) or info.rss
        return now / 2**20, peak / 2**20
    except psutil.Error:
        return None


def vm_hwm(pid):
    try:
        with open(f'/proc/{pid}/status') as f:
            for line in f:
                if line.startswith('VmHWM:'):
                    return int(line.split()[1]) * 1024
    except OSError:
        pass
    return None


def run_once(args, index, out):
    directory = out / f'pregen-{index}'
    shutil.rmtree(directory, ignore_errors=True)
    directory.mkdir(parents=True)
    port = args.port = lab.free_port()
    props = dict(sb.PROPERTIES, **{'server-port': str(port), 'level-seed': str(args.seed), 'horizon-pregen': 'true'})
    (directory / 'server.properties').write_text(''.join(f'{k}={v}\n' for k, v in props.items()))
    (directory / 'eula.txt').write_text('eula=true\n')
    # server_command's settings for the other servers and Horizon's extras, all off.
    args.anticheat = args.dab = False
    args.heap, args.pumpkin = '4G', None
    command = sb.server_command('horizon', directory, args)
    env = dict(os.environ, **dict(pair.partition('=')[::2] for pair in args.env))
    server = sb.Server(command, directory, out / f'pregen-{index}.log', env=env)
    side = 2 * (args.radius // 16) + 1
    result = {'radius': args.radius, 'chunks': side * side, 'env': args.env}
    try:
        server.wait_for(sb.DONE, 600)
        mark = server.count()
        cpu_before = cpu_seconds(server.process.pid)
        memory_before = memory_mb(server.process.pid)
        started = time.time()
        server.console(f'pregen start {args.radius} square 0 0')
        wait_after(server, mark, args.timeout)
        seconds = time.time() - started
        cpu_after = cpu_seconds(server.process.pid)
        memory_after = memory_mb(server.process.pid)
        result.update({'seconds': round(seconds, 2), 'chunks_per_second': round(side * side / seconds, 1)})
        # The CPU time the server spent on the pregeneration (all threads): what a GPU takes off it.
        if cpu_before is not None and cpu_after is not None:
            cpu = cpu_after - cpu_before
            result.update({'cpu_seconds': round(cpu, 2), 'cpu_ms_per_chunk': round(cpu * 1000 / (side * side), 3)})
        # Memory: at the start of the pregeneration, at its end, and the peak over the run.
        if memory_before is not None and memory_after is not None:
            result.update({
                'memory_start_mb': round(memory_before[0]),
                'memory_end_mb': round(memory_after[0]),
                'memory_peak_mb': round(memory_after[1]),
            })
    except Exception as e:  # reported; the next run still goes
        result['error'] = str(e)
    finally:
        server.stop()
    if args.region_hash:
        result['regions'] = region_hashes(directory)
    return result


def wait_after(server, mark, timeout):
    """Waits for the pregen `Done.` line printed after line `mark`."""
    deadline = time.time() + timeout
    pattern = re.compile(DONE_PREGEN)
    while time.time() < deadline:
        if any(pattern.search(line) for line in server.since(mark)):
            return
        if server.process.poll() is not None:
            raise RuntimeError('the server exited:\n' + '\n'.join(server.since(0)[-20:]))
        time.sleep(0.2)
    raise RuntimeError(f'no pregen Done within {timeout} s')


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    parser.add_argument('--radius', type=int, default=1024, help='blocks (default 1024: 129 x 129 chunks)')
    parser.add_argument('--seed', type=int, default=12345)
    parser.add_argument('--repeat', type=int, default=1)
    parser.add_argument('--timeout', type=int, default=3600)
    parser.add_argument('--env', action='append', default=[], help='NAME=VALUE for the server, repeatable')
    parser.add_argument('--region-hash', action='store_true')
    parser.add_argument('--out', type=Path)
    parser.add_argument('--connect', default='127.0.0.1')
    args = parser.parse_args()
    out = lab.LOCAL / 'pregen-bench'
    out.mkdir(parents=True, exist_ok=True)
    results = [run_once(args, i, out) for i in range(args.repeat)]
    for r in results:
        print(json.dumps({k: v for k, v in r.items() if k != 'regions'}))
    if args.out:
        args.out.write_text(json.dumps(results, indent=2) + '\n')


if __name__ == '__main__':
    main()
