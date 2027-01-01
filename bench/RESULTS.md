# Results

1 January 2027, 12:39 to 12:52 AM PST, on an Intel Core i9-10910 in a Linux container that no other job used, pinned to one
CPU. Load was still falling from earlier jobs at the start. Each call goes from a file in memory to a new buffer. One
warm-up run is dropped, then 5 runs are timed (200 for small files), and the numbers are medians. What was decompressed had
the right length, and `oracle/` checks contents.

Milliseconds / megabytes written for the 12 files of the Silesia corpus (211.9 MB), the sum of the files' medians. Small:
microseconds for 10 pieces of `samba` and `xml` of 200 to 64,000 bytes. Decompression is of files by Python's gzip, level 6.

| library | level 1 | level 6 | level 9 | decompress | small, level 6 | small, decompress |
|---|---|---|---|---|---|---|
| **rattle_flate2**, Rattle | 931 / 79.25 | 1792 / 67.21 | 3532 / 65.24 | 222 | 1497 | 193 |
| **rattle_flate2**, cargo | 1377 / 79.25 | 3338 / 67.21 | 5714 / 65.24 | 296 | 2873 | 302 |
| flate2 1.1.11, zlib-rs | 1263 / 94.13 | 3482 / 68.90 | 7002 / 67.58 | 515 | 2293 | 464 |
| flate2 1.1.11, miniz_oxide (its default) | 1448 / 87.60 | 8855 / 68.10 | 13663 / 67.80 | 523 | 4215 | 474 |
| flate2 1.1.11, zlib-ng (C) | 1387 / 94.13 | 3207 / 68.90 | 7567 / 67.58 | 410 | 2260 | 363 |
| zstream-rt `4f65d5d5` | 957 / 79.25 | 1689 / 67.21 | 3617 / 65.24 | 255 | 1827 | 190 |
| rattle-gz `4b127cf4` | 609 / 77.64 | 2176 / 66.79 | 3534 / 65.13 | 260 | 2223 | 434 |
| johnpyp/rattle-libs `e5e4f1ad` | 2850 / 87.30 | 5632 / 68.81 | 7715 / 67.93 | 1428 | 4134 | 1067 |
| rattle-gzip `0a5e41f9` | no compressor | no compressor | no compressor | 1547 | - | 1228 |

What loses, with Rattle's build against Rattle's and cargo's against cargo's unless it says otherwise:

- rattle-gz is faster at level 1 (609 ms to 931) and writes 2.0% less there. It writes 0.6% less at level 6 and 0.2% less at 9.
  It compresses whole buffers only, so its encoder sees all of the text at once.
- zstream-rt, whose codec this is, was faster at level 6 (1689 ms to 1792), and slower at 1, 9 and to decompress. The bytes
  are the same, and single files differ by up to 1.6 times either way, which is noise and not code.
- With cargo it is slower than flate2 at level 1 (1377 ms to 1263 with zlib-rs), and about even with zlib-ng at 1 and 6.
  The cargo build is 1.3 to 1.9 times slower than Rattle's build of the same algorithm.
- Small texts with cargo take longer to compress than with flate2's zlib-rs and zlib-ng (2873 us to 2293 and 2260).
- Texts of 200 and 1000 bytes: johnpyp/rattle-libs compresses them 1.5 to 3 times faster, and zlib-ng up to 2 times.

## Commands

Rattle at `3237c149`, rustc 1.96.1. Rattle's programs have `o3 = True`, `whole_program = True` and `proved = False`, which
changes what is checked and not the code. Cargo's have `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, with the features
`zlib-rs`, the default ones, or `zlib-ng`, each built alone. zlib-rs is 0.6.10 and miniz_oxide 0.9.1. These
numbers are from before the oracle moved to flate2 1.2.0, and before the decoder kept the reason of a fault.

Each contender has a program `PROG c|d LEVEL RUNS FILE..`, which prints the file, the size of the output and each run's
nanoseconds. `raw.txt` has all these lines. The calls, for all contenders in turn:

```
taskset -c 4 PROG c 1 5 silesia/*      # and for 6 and 9
taskset -c 4 PROG c 6 200 small/*.txt
taskset -c 4 PROG d 0 5 gz6/*.gz
taskset -c 4 PROG d 0 200 small/*.gz
```

The first field of a line in `raw.txt` is who compiled it and what it is, and the second the direction and level.

## The same bytes from both compilers

`bazel run //bench:bench_flate2` and `cargo run --release` in this folder print the same 14 checksums:

```
deflate_xml_16m 1 725e769dc816f2fe
inflate_write_xml_16m 1 6d55f9397799cfd4
inflate_read_xml_16m 1 c9b70c8c147c47f9
streams_level_0 45 68427f976a001cee
streams_level_1 45 17391b60db61fa85
streams_level_2 45 2c165499b1d8db38
streams_level_3 45 2c165499b1d8db38
streams_level_4 45 2c165499b1d8db38
streams_level_5 45 2c165499b1d8db38
streams_level_6 45 2c165499b1d8db38
streams_level_7 45 2459b06b00285e1d
streams_level_8 45 cd32df5baafcffe1
streams_level_9 45 38ff71aca7b9c17c
streams_level_10 45 964f86828ac3d333
```
