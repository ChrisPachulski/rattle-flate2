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

Rattle builds `codec/`, and cargo builds `src/twin`, which `twin/make.py` writes from it. At level 1, `whole` uses
`deflate` of Rattle's `examples/zlib`, which needs all of the text at once; `twin/from_rattle` has its source for the twin.

## What was tested

- 17 unit tests, which pass under rustc (`cargo test`) and under Rattle (`bazel test //:rattle_flate2_test`).
- 27 tests in `oracle/` against flate2 1.2.0 with zlib-rs 0.6.10, all passing: `cd oracle && cargo test --release`.
  For each of the three formats: 200,000 streams that flate2 wrote, 400,000 damaged ones, 600,000 with odd codes, 100,000
  through readers and writers that stop and fail, and 200,000 inputs compressed here and read back by flate2. Also 200,000
  files of many members, 40,000 headers from `GzBuilder`, 20,000 inputs at each level, 40,000 streams that stop and go
  on by `into_parts`, and 60,000 whole buffers.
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
3. **Builds by cargo are not covered.** `src/twin` comes from a text transformation that is tested, not proved, and its
   loads and stores, in `bytes.rs`, are written by hand in safe Rust.

## Speed

Milliseconds / megabytes written for the Silesia corpus (211.9 MB), medians of 5 runs on one quiet machine:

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

Differences under 15% are within the noise. rattle-gz writes 0.6% and 0.2% less at levels 6 and 9. With cargo, small texts at level 1 take longer than with flate2's zlib-rs and
zlib-ng. `bench/RESULTS.md` has the rest, with decompression, other libraries, commands and all numbers. With cargo,
`RUSTFLAGS="-C target-cpu=x86-64-v3"` is faster still, on processors since about 2013.

## Limits

- Level 1 of `whole` writes other bytes than level 1 of the readers and writers. Levels 2 to 6 write the same bytes. Levels above 9 are 10, which is slower than 9 and writes less.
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
