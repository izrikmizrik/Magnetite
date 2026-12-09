# CPU/GPU server work: the baseline (stage 0)

Before any of the server's CPU or GPU changes (`docs/server-next.md`), one build (`--profile fast`) and one world:
seed 12345, `minecraft:normal`. AMD Ryzen 7 5700 (8 cores, 16 threads), 16 GB, AMD Radeon RX 7600 (gfx1102,
driver HIP 7.2), Windows 11, 2026-12-09. Raw output is in `raw/`.

## Chunk generation, by stage

```sh
chunkgen_bench .local/horizon-client/26.3 --seed 12345 --size 32 --threads T --dimension D --warmup --json --no-map
```

1,024 proto chunks (32 × 32), ms per chunk on one thread:

| Dimension | Biomes | Noise (fill) | Surface | Structures | Carvers | Proto chunks/s, 1 / 8 / 16 threads |
|---|---:|---:|---:|---:|---:|---|
| Overworld | 0.21 | 2.41 | 1.14 | 0.25 | 0.49 | 220 / 1,052 / 1,334 |
| Nether | 0.07 | 0.32 | 1.15 | 0.10 | 0.30 | 511 / 2,860 / 3,362 |
| End | 0.02 | 0.27 | 0.00 | 0.03 | 0.01 | 2,912 / 22,491 / 22,932 |

Decorating 900 overworld chunks takes 2.70 s on one thread (3.0 ms a chunk), lighting not counted.

So an overworld chunk costs about 7.5 ms of one thread: 3.76 ms of base (biomes, noise fill, surface), which a GPU
could assemble, and 3.74 ms of the rest (structures, carvers, decoration), which stays on the CPU. A perfect GPU
base therefore gives full generation at most about 2×. Per thread the work gets slower with more threads
(4.5 → 7.6 → 12.0 ms a chunk at 1 / 8 / 16): the machine's 8 cores and shared caches, not locks.

## Far terrain tiles (LOD)

```sh
lod_grid_bench .local/horizon-client/26.3 --seed 12345 --tiles 64 [--approximate]
```

| Level (tile width) | Exact, ms/tile | Approximate, ms/tile |
|---|---:|---:|
| 0 (16 blocks) | 3.1 | 2.7 |
| 2 (64) | 9.9 | 7.8 |
| 4 (256) | 11.0 | 8.5 |
| 6 (1,024) | 9.4 | 6.5 |

## `/pregen` on the dedicated server

```sh
HORIZON_BENCH_BIN=<build dir> python tools/pregen_bench.py --radius 1024 --repeat 2 --region-hash --out pregen.json
```

16,641 chunks in 25.9 s and 26.1 s: about **640 chunks/s** (`pregen.json`). The two runs' regions differ in one
chunk's generated fields, (48, 62), section Y 0: blocks changed by ticks during the pregeneration (fluids, most
likely), not by generation. Comparisons after a change have to freeze ticks or allow for it.

## Players (bots)

```sh
HORIZON_BENCH_BIN=<build dir> python tools/server_bench.py --servers horizon --bots 50,100,200 --behaviour mixed \
  --join-every 0.25 --warmup 60 --seconds 120 --explore-speed 0.8 --profile --out bots.json
```

| Bots | MSPT avg | p95 | p99 | Ticks > 50 ms (of 2,400) | CPU | RSS MB | Chunks sent/s |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 50 | 16.2 | 18.7 | 27.6 | 0 | 67% | 794 | 318 |
| 100 | 24.2 | 28.3 | 35.3 | 0 | 100% | 819 | 630 |
| 200 | 41.3 | 45.5 | 53.2 | 36 | 168% | 964 | 1,266 |

Every run kept 20 TPS. Where the tick goes (`horizon-perf summary bots-N.hzperf --side server`, the summaries in
`bots-N-profile.txt`), ms a tick:

| Bots | Players' connections (`tick_lan`) | Mobs (`tick_mobs`) | of it spawning | Blocks | Items | Block entities |
|---:|---:|---:|---:|---:|---:|---:|
| 50 | 4.5 | 5.2 | 2.3 | 2.2 | 2.2 | 0.4 |
| 100 | 9.5 | 7.0 | 3.1 | 2.6 | 2.2 | 0.6 |
| 200 | 22.1 | 9.9 | 4.3 | 2.9 | 2.3 | 1.1 |

The whole tick runs on one thread: 1.7 cores busy of 16 at 200 bots, chunk generation 0.07 of them (the bots
mostly walk generated land). The players' share grows fastest (28% of the tick at 50 bots, 53% at 200):
entity tracking and sending per player. That is the first target of the CPU stages (1–3); generation is not
what limits a full server here.

## GPU: one noise function (step 5a)

`cargo test -p horizon-gpu --test hip_noise -- --nocapture`: overworld continentalness (18 Perlin layers) at 2²⁰
points, three seeds. **0 differing values**; one CPU thread about 440 ms, the RX 7600 10.4 ms including the copies.
Built with `HORIZON_GPU_HIP_FLAGS=-ffp-contract=fast` (fused multiply-add allowed), 958,000 of the 1,048,576
values differ: the test catches a GPU that rounds differently.
