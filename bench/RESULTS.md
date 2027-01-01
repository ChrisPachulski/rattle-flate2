# Results

## Compression, after level 1 for whole buffers and the faster twin

1 January 2027, 1:57 to 2:10 AM PST, on the same machine with no other job, by `taskset -c 4 PROG c LEVEL 5 silesia/*`. Milliseconds /
megabytes written for the 12 files of Silesia, the sum of the files' medians of 5 runs. `raw2.txt` has every run. "Before" is
this library without the two changes.

| | level 1 | level 6 | level 9 |
|---|---|---|---|
| GzEncoder, Rattle | 809 / 79.25 | 1752 / 67.21 | 4579 / 65.24 |
| `whole::gzip`, Rattle | 474 / 77.64 | the same as above | the same as above |
| GzEncoder, cargo | 941 / 79.25 | 2199 / 67.21 | 4655 / 65.24 |
| `whole::gzip`, cargo | 618 / 77.64 | the same as above | the same as above |
| flate2 1.2.0, zlib-rs 0.6.10 | 1026 / 94.13 | 3575 / 68.90 | 8943 / 67.58 |
| flate2 1.2.0, miniz_oxide 0.9.1 (its default) | 1285 / 87.60 | 8682 / 68.10 | 14919 / 67.80 |
| flate2 1.2.0, libz-ng-sys 1.1.33 (C) | 975 / 94.13 | 3909 / 68.90 | 9451 / 67.58 |
| rattle-gz `4b127cf4` | 557 / 77.64 | 1756 / 66.79 | 4479 / 65.13 |
| before: GzEncoder, Rattle | 832 / 79.25 | 1833 / 67.21 | 4054 / 65.24 |
| before: GzEncoder, cargo | 1180 / 79.25 | 3283 / 67.21 | 7543 / 65.24 |

- `whole::gzip` and `whole::zlib` use the compressor of Rattle's `examples/zlib` at level 1.
- rustc made slow code of the twin for two reasons: loads put together from bytes and a vector comparison written as a loop,
  which are now words; and checks of lengths that Rattle's build has proofs for, of which a few lengths stated at the start
  of the planner's loops remove most. Rattle also builds for x86-64-v3 and cargo for any x86-64:
  `RUSTFLAGS="-C target-cpu=x86-64-v3"` made the twin up to 15% faster in trials on a busy machine.
- Noise: the two Rattle builds of GzEncoder are the same code, and differ by 3% to 13%. So `whole::gzip` and rattle-gz, which run the
  same search at level 1, count as equal.
- Losses: rattle-gz writes less at levels 6 and 9 (0.6% and 0.2%). With cargo, small texts at level 1 take 903 us in all by
  GzEncoder, against 687 with zlib-ng and 844 with zlib-rs.
- Decompression was timed too, but the numbers are not used: two builds of the same decoder were 408 ms and 230 ms. Neither
  change is about decompression.

## The first measurement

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
streams_level_0 45 3d92bd1322a8210c
streams_level_1 45 9297516924d437a7
streams_level_2 45 033747b575c6af26
streams_level_3 45 033747b575c6af26
streams_level_4 45 033747b575c6af26
streams_level_5 45 033747b575c6af26
streams_level_6 45 033747b575c6af26
streams_level_7 45 da261132e0d7e2ed
streams_level_8 45 ff518657a1f6c450
streams_level_9 45 8779eb38d4db32e8
streams_level_10 45 8090bcdce1ad4bde
```
