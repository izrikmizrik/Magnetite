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

## Stage 1, first step: the locator bar's helper threads

The same 200-bot run, with finer spans inside `tick_lan`, found half of it in one call:
`lan_update_waypoints` (the locator bar, `ServerWaypointManager`), 12.7 ms a tick, 6.5 ms of it waiting.
Its moves were already worked out by receiver on several threads, but `horizon_threads::par_chunks_mut`
started up to 15 OS threads with 136 MB stacks on every call. Two calls in entity tracking did the same.

1. The three calls go to the tick's helper pool (`horizon_client::parallel::par_chunks_mut`).
2. The locator bar's packets (one per pair of players that moved, as vanilla sends them) are encoded on the
   pool too; the tick thread only queues the bytes, each player's in their order.

| Run (200 bots) | MSPT avg | p95 | p99 | Ticks > 50 ms | `tick_lan` | locator bar |
|---|---:|---:|---:|---:|---:|---:|
| before, spans build (`raw/bots200-spans.json`) | 43.4 | 48.7 | 57.4 | 128 | 23.2 | (in 11.9) |
| before, finer spans (`raw/bots200-spans2.json`) | 48.0 | 55.2 | 60.5 | — | 25.4 | 12.7 |
| helper pool (`raw/bots200-pool.json`) | 39.2 | 44.1 | 49.3 | 64 | 18.3 | 6.4 |
| + encoding on the pool (`raw/bots200-encode.json`, `bots-200-after-waypoints.hzperf`) | 35.8 | 39.7 | 46.9 | 12 | 16.4 | 5.1 |

Whole-tick numbers move by a few ms between runs of the same code (41.3, 43.4 and 48.0 before the change); the
locator bar's own span and its wait (6.5 ms to 0.1) are the measurement that holds. Packets, their order per
player, and what each player sees are unchanged.

Two follow-ups measured on the same build and world, and not kept:

| Run (200 bots) | MSPT avg | locator bar |
|---|---:|---:|
| the locator bar's bodies queued as one batch per player (`raw/bots200-batch2.json`) | 37.8 | 5.1 |
| the same with `HORIZON_PARALLEL_TICK=1` (`raw/bots200-parallel2.json`) | 36.5 | 5.1 |

Batching gives nothing (the queueing was not the cost), so it was reverted. The parallel tick gives nothing here
either: the phases it shares out are not the heavy ones in this run (natural spawning stays serial unless the
`upstream-parallel-mobs` feature is built). Three earlier runs were thrown away: a stray `grep` over the whole
drive ran beside them.

## `/pregen` with the terrain density on the GPU (stages 6 and 7, first step)

`HORIZON_GPU=1` computes `final_density` for `/pregen`'s next rows on the GPU, 256 chunks a batch, and the noise
fill takes it (`crates/horizon-client/src/gpu_density.rs`). Same build, same radius (1024 blocks, 16,641 chunks),
`tools/pregen_bench.py --region-hash`:

| Run | chunks/s |
|---|---:|
| CPU (`raw/pregen-cpu.json`) | 581 |
| GPU (`raw/pregen-gpu.json`) | 624 |
| CPU (`raw/pregen-cpu1.json`) | 649 |
| CPU (`raw/pregen-cpu2.json`) | 657 |
| GPU (`raw/pregen-gpu1.json`) | 612 |

The runs of one build spread over 12 %, more than the density's share of a chunk (about 0.8 of 7.5 ms), so no
speed-up shows yet; the gain is for when the fill, the aquifer and the surface move too. The point of the GPU here
is CPU time left to the tick, which these runs don't measure; the next ones count CPU seconds a chunk.

The worlds: the two CPU runs differ in 7,378 chunks, CPU against GPU in 7,423 and 7,554, all in scheduled block
and fluid ticks, block entities and a few sections' block light, the noise of ticks running during the
pregeneration. Five sections differ in `block_states` between CPU and GPU, one between the two CPU runs: decoded,
every one holds the same blocks (only the palette's order differs). No block differs.

## The aquifer's share of the fill, and shared surface levels

Measured in `chunkgen_bench` (1,024 overworld chunks, one thread) with temporary counters, not committed: the noise
fill without the density costs about 0.9 ms a chunk, of which the aquifer about 0.5 ms (11,000 calls a chunk,
the timer's own cost taken off). Its noises are a small part (barrier 4 ms, cell statuses 165 ms over 1,105
fills); the rest is the cell search and the pressure, block by block. The surface levels the aquifer reads cost
about 0.2 ms a chunk: each chunk's aquifer computed about 120 columns, 16 of them its own.

`SurfaceCache` (`crates/horizon-world/src/worldgen/aquifer/surfaces.rs`) shares them between the plain chunks of a
world. Same build, `--own-surfaces` turning it off (`raw/cg-shared-surfaces.log`):

| | own levels | shared levels |
|---|---:|---:|
| 1 thread, chunks/s | 225, 234 | 233, 243 |
| noise and aquifer, ms a chunk | 2.36, 2.28 | 2.23, 2.16 |
| 8 threads, chunks/s | 1,230, 1,089 | 1,267, 1,244 |

About 0.12 ms of CPU a chunk less, the same blocks (`crates/horizon-world/tests/shared_surfaces.rs`: 100 chunks
with and without sharing).

## The aquifer on the GPU: CPU time a chunk

`/pregen` of radius 1,024 (16,641 overworld chunks), seed 12345, same build, `tools/pregen_bench.py`, which now
counts the server's CPU seconds (`cpu_ms_per_chunk`: every thread's time over the chunks). With `HORIZON_GPU=1`
the GPU computes the terrain density and every block's aquifer answer, a byte each, for the rows the workers reach
next (`raw/pregen-aquifer-*.json`):

| | CPU ms a chunk | chunks/s | chunks taken from the GPU |
|---|---:|---:|---:|
| CPU, round 1 | 19.7 | 588 | |
| GPU, round 1 | 17.4 | 667 | 10,238 of 15,790 |
| CPU, round 2 | 19.6 | 604 | |
| GPU, round 2 | 17.8 | 631 | 9,682 of 15,790 |

About 2 ms (10 %) of CPU a chunk less. Getting there took three fixes, each measured the same way:

- The GPU first got the band the workers were generating, which they had already started on: it ran all the time
  and 0 chunks took its answers (20.1 and 20.7 ms a chunk, more than the CPU alone). It now gets the rows past the
  workers' reach, about 1,024 chunks ahead, and drops a chunk the workers generated without it.
- A thread waiting for the GPU spun on its core; HIP now blocks it (`hipDeviceScheduleBlockingSync`).
- A batch of 256 chunks took 87 ms, 31 of them copying back the density and a 32-bit answer a block (8 bytes a
  block). The fill needs only the density's sign, so each block's answer is one byte that carries it: the copy
  takes 4.5 ms and the batch 57 ms (`crates/horizon-gpu/tests/aquifer_profile.rs`, run on demand). What is left:
  the density 25 ms, the barrier noise 13, the surface levels the CPU gives 7.5, the cells 1.6, the blocks 5.

A third of the chunks still miss the GPU (the workers outrun it at the start of each strip). The worlds: the
region files differ in 3 of 36 between CPU and GPU and in 4 of 36 between the two CPU runs (ticks and palette
order, as above); `crates/horizon-gpu/tests/hip_aquifer.rs` checks 105 chunks block for block, every answer
against the CPU's and the fill from the signs alone.

## Where the CPU time of `/pregen` goes, and the GPU asked for the right chunks

The server now logs the chunk workers' time by job kind when `/pregen` ends (`streaming::job_stats`), and the
GPU's misses: chunks never asked for, by row. A CPU-only run of radius 1,024 spends, a chunk: generation 9.0 ms
(noise, aquifer, surface, carvers), decoration 4.4, light 1.6, finishing 0.4; the rest of its 18.7 ms is the server
thread, saving and compression.

The misses were all chunks never asked for, 6 to 9 rows before the first one asked: the workers generate 4 chunks
past the band (`streaming::BAND_REACH`), and the GPU was asked from 9 on, so the rows between were never asked.
Asking from the reach on, and counting only the queue against the limit (`raw/pregen-reach-*.json`):

| | CPU ms a chunk | chunks/s | peak memory, MB | from the GPU |
|---|---:|---:|---:|---:|
| CPU, round 1 | 19.2 | 565 | 709 | |
| GPU, round 1 | 16.5 | 727 | 993 | 13,941 of 15,790 |
| CPU, round 2 | 19.1 | 642 | 702 | |
| GPU, round 2 | 16.1 | 749 | 981 | 13,941 of 15,790 |

About 3 ms (15 %) of CPU a chunk less; generation 8.3 → 6.0 ms a job. The 1,849 misses left are the first band,
generated before anything was asked. The GPU costs about 280 MB more at the peak (HIP's runtime, the answers
computed ahead in RAM, the batches' buffers): the next step keeps the answers in VRAM. `pregen_bench` now records
the memory at the start and end of the pregeneration and its peak. Region files differ in 3 of 36 between CPU and
GPU, as between two CPU runs.

## Players flying over new land: the GPU asked from where they head

20 bots exploring at 15 blocks a second (`server_bench.py --bots 20 --behaviour explore --explore-speed 15
--warmup 20 --seconds 90`), two rounds each, the GPU asked for the chunks ahead of each player (`gpu_prefetch`:
a cone from its last movement, as far as the lead takes it). The lead decides how much is caught and how much RAM
waits; the server's default is now 10 s (`[gpu] lead_seconds`), its RAM capped by `[gpu] ram_mb` (5 % of memory).

| lead | | MSPT p50 | p95 | CPU % | RSS, MB | from the GPU | answers waiting |
|---|---|---:|---:|---:|---:|---:|---:|
| 3 s | CPU | 79.7–80.1 | 98.4–98.6 | 480–489 | 1,295 | | |
| 3 s | GPU | 76.6–78.9 | 93.1–98.4 | 446–458 | 1,648 | 64 % | 206 MB |
| 10 s | CPU | 75.6–78.2 | 93.2–99.9 | 484–491 | 1,290 | | |
| 10 s | GPU | 71.4–75.8 | 86.2–93.4 | 437–443 | 1,945 | 86 % | 517 MB |

With 10 s the GPU gives 86 % of the chunks (15,119 of 17,514), and the server takes about 10 % less CPU with
shorter ticks; it holds about 650 MB more (the answers waiting, HIP's runtime). With 6 s (an earlier round) it
was 80 % and about 340 MB waiting.
