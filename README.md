<h1 align="center">rattle_flate2</h1>

<p align="center"><em>Squeeze it, send it, get every byte back.</em></p>

gzip, zlib and raw deflate for [Rattle](https://github.com/anthropics/rattle) and Rust. With cargo it has no dependencies. It has the names
of the [flate2](https://github.com/rust-lang/flate2-rs) crate (compared with 1.2.0).

## Features

- **A proved codec.** What `whole::gzip` writes, `whole::gunzip` gives back: see Proof status for the contracts.
- **Three formats.** gzip, zlib and raw deflate, each to compress and to decompress, at levels 0 to 10.
- **Streams.** Types in `read`, `bufread` and `write` wrap a reader or a writer, and `Compress` and `Decompress` go from
  one buffer to another. `MultiGzDecoder`, `GzBuilder`, `GzHeader` and `Crc` are there too.
- **Checked against the original.** `oracle/` holds it against flate2 1.2.0.

## Usage

With Bazel, in your `MODULE.bazel`:

```starlark
bazel_dep(name = "rattle")
local_path_override(module_name = "rattle", path = "/path/to/rattle/rattle")

bazel_dep(name = "rattle_flate2")
git_override(
    module_name = "rattle_flate2",
    remote = "https://github.com/ChrisPachulski/rattle-flate2.git",
    branch = "main",  # or pin it: commit = "..."
)
```

and `"@rattle_flate2//:rattle_flate2"` in the `deps` of your crate. `rattle` is the `rattle/` folder of a checkout of
[Rattle](https://github.com/anthropics/rattle) whose compiler is built; change its path in this repository's
`MODULE.bazel` too if you build here.

With cargo (Rust 2024 edition; tested with 1.96): `rattle_flate2 = { git = "https://github.com/ChrisPachulski/rattle-flate2" }`.

```rust
use std::io::{Read, Write};
use rattle_flate2::{Compression, read::GzDecoder, write::GzEncoder};

let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
encoder.write_all(b"hello hello hello")?;
let gz = encoder.finish()?;

let mut text = Vec::new();
GzDecoder::new(gz.as_slice()).read_to_end(&mut text)?;
```

To compress a whole buffer: `whole::gzip(text, Compression::default())`, and back: `whole::gunzip(&gz)`.

## How it works

```mermaid
%%{init: {"flowchart": {"defaultRenderer": "elk"}} }%%
flowchart TD
    api["read, bufread, write, Compress, Decompress: Rust, memory safety proved"] --> engine["src/engine.rs: Rust, memory safety proved"]
    whole["whole: gzip, zlib, gunzip"] --> codec
    engine --> codec["codec/: Rattle, with contracts"]
    codec -->|"twin/make.py takes the contracts off"| twin["src/twin: the same code in Rust, for cargo"]
```

Rattle builds `codec/`, and cargo builds `src/twin`, which `twin/make.py` writes from it.

## What was tested

- 17 unit tests, which pass under rustc (`cargo test`) and under Rattle (`bazel test //:rattle_flate2_test`).
- 26 tests in `oracle/` against flate2 1.2.0 with zlib-rs 0.6.10, all passing: `cd oracle && cargo test --release`.
  For each of the three formats: 200,000 streams that flate2 wrote, 400,000 damaged ones, 600,000 with odd codes, 100,000
  through readers and writers that stop and fail, and 200,000 inputs compressed here and read back by flate2. Also 200,000
  files of many members, 40,000 headers from `GzBuilder`, 20,000 inputs at each level, and 40,000 streams that stop and go
  on by `into_parts`.
- All of these compare the output, what was read, the error, and what later calls say after a fault. For the 3,000,000 damaged and odd streams, 1,014 comparisons
  ended with the other of two errors, or a call apart: see Limits.
- `bench/` prints the same 14 checksums when rustc and when Rattle compiled it. 11 of them are over what each level writes
  for 45 inputs, so the twin and the proved codec write the same there.

## Proof status

Three parts, from most to least proved, with Rattle at commit `3237c149`:

1. **`codec/` has contracts about results.** They name the reference decoders of Rattle's `examples/zlib` and of zstream-rt.
   In `codec/whole/src/lib.rt`:

   ```
   pub fn compress(format: Format, text: &[u8], level: u8) -> Vec<u8>
       ensures { Decodes format text.now result }
   pub fn decompress(file: &[u8]) -> Option<Vec<u8>>
       ensures { result ≡ gunzip file.now }
   pub fn round_trip(text: &[u8], level: u8) -> Option<Vec<u8>>
       ensures { result ≡ Some text.now }
   ```

   `whole::gzip` and `whole::zlib` are `compress`, and `whole::gunzip` is `decompress`. `decompress` is `#[partial]`: that it
   ends isn't proved. The encoder's `entitle` is proved to write a header that the reference reads past, for any extra
   field, name, comment and time, and its `drive` to take input, flush and end without losing any of the stream.
2. **`src/` is `.rs`.** For it the proof means memory safety and nothing more. So these are tested and not proved: the zlib
   header and trailer on the way in, the gzip header's parser and the trailer's check in the readers and writers, the loops
   around the codec, `Compress`, `Decompress` and `Crc`.
3. **Builds by cargo are not covered.** `src/twin` comes from a text transformation that is tested, not proved.

## Speed

Milliseconds / megabytes written for the Silesia corpus (211.9 MB), medians of 5 runs on one quiet machine.
Measured with flate2 1.1.11, zlib-rs 0.6.10, miniz_oxide 0.9.1 and libz-ng-sys 1.1.33, before the oracle moved to flate2 1.2.0:

| library | level 1 | level 6 | level 9 | decompress |
|---|---|---|---|---|
| **rattle_flate2**, Rattle | 931 / 79.25 | 1792 / 67.21 | 3532 / 65.24 | 222 |
| **rattle_flate2**, cargo | 1377 / 79.25 | 3338 / 67.21 | 5714 / 65.24 | 296 |
| flate2 1.1.11, zlib-rs | 1263 / 94.13 | 3482 / 68.90 | 7002 / 67.58 | 515 |
| flate2 1.1.11, miniz_oxide (its default) | 1448 / 87.60 | 8855 / 68.10 | 13663 / 67.80 | 523 |
| flate2 1.1.11, zlib-ng (C) | 1387 / 94.13 | 3207 / 68.90 | 7567 / 67.58 | 410 |
| zstream-rt `4f65d5d5` | 957 / 79.25 | 1689 / 67.21 | 3617 / 65.24 | 255 |
| rattle-gz `4b127cf4` | 609 / 77.64 | 2176 / 66.79 | 3534 / 65.13 | 260 |
| johnpyp/rattle-libs `e5e4f1ad` | 2850 / 87.30 | 5632 / 68.81 | 7715 / 67.93 | 1428 |
| rattle-gzip `0a5e41f9` | no compressor | no compressor | no compressor | 1547 |

It loses to rattle-gz at level 1, in time and size, and by 0.2% to 0.6% in size at 6 and 9. With cargo it loses to flate2 with
zlib-rs at level 1, and on small texts. `bench/RESULTS.md` has the rest, with commands and all numbers.

## Limits

- Levels 2 to 6 write the same bytes. Levels above 9 are 10, which is slower than 9 and writes less.
- Compressed bytes differ from flate2's.
- `FlushCompress::Full` flushes, but keeps the history, so nobody can start to decompress there.
- No preset dictionaries, no choice of window size, and no `GzDecoder::reset`.
- A stream that is damaged may fail with "incomplete" where flate2 says "corrupt", or the other way round, and a reader may
  give a few bytes more or fewer before the error, if the fault is where the input was cut into pieces.
- After a fault, later calls repeat its reason, as flate2 does with zlib-rs 0.6.10. With zlib-rs 0.6.8 they say "repeated
  call with bad state".
- Damaged streams are judged as zlib-rs does. flate2's other backend, miniz_oxide, differs in places.
- x86-64 Linux is the only platform that was tested.

## Credits

MIT, see `LICENSE`, but for `codec/`, `src/twin/` and `twin/from_rattle/`, which are Apache-2.0. `NOTICE` names every
source. The codec is [zstream-rt](https://github.com/dkturingfz/zstream-rt) by its authors, which builds on `examples/zlib` of
[Rattle](https://github.com/anthropics/rattle). The API and the error messages follow flate2 by Alex Crichton.
