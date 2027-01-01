<h1 align="center">rattle_flate2</h1>

<p align="center"><em>Squeeze it, send it, get every byte back.</em></p>

gzip, zlib and raw deflate for [Rattle](https://github.com/anthropics/rattle) and Rust, with no dependencies. It has the names
of the [flate2](https://github.com/rust-lang/flate2-rs) crate (compared with 1.1.11).

## Features

- **Three formats.** gzip, zlib and raw deflate, each to compress and to decompress.
- **Streams.** Types in `read` wrap a reader, types in `write` wrap a writer.
- **Checked against the original.** `oracle/` holds it against flate2 1.1.11.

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

## How it works

```mermaid
%%{init: {"flowchart": {"defaultRenderer": "elk"}} }%%
flowchart TD
    plain[/"plain bytes"/] --> enc["GzEncoder, ZlibEncoder, DeflateEncoder"]
    enc --> stream[("gzip, zlib or raw deflate")]
    stream --> dec["GzDecoder, ZlibDecoder, DeflateDecoder"]
    dec --> back[\"the same bytes"/]
```

## What was tested

- 11 unit tests, which pass under rustc (`cargo test`) and under Rattle (`bazel test //:rattle_flate2_test`).
- 21 tests in `oracle/` against flate2 1.1.11 with its zlib-rs backend, all passing: `cd oracle && cargo test --release`.
  For each of the three formats: 200,000 streams that flate2 wrote, 400,000 damaged ones, 600,000
  with odd codes, 100,000 through readers and writers that stop and fail, and 200,000 inputs compressed here and read
  back by flate2.
- `bench/` prints the same 3 checksums when rustc and when Rattle compiled it. No speed is claimed here.

## Proof status

The Rattle build of this crate and of its tests is proved (`bazel build //:rattle_flate2` checks it), with Rattle at commit
`3237c149`. For `.rs` files such a proof means memory safety, no undefined behaviour, and nothing more. There are no
contracts here, so nothing is proved about what the functions return, and the code can still panic, run forever or
give wrong answers. Builds by cargo are not covered.

## Limits

- One compression level, which is about flate2's level 6. Compressed bytes differ from flate2's. In the oracle's three
  samples they were 0.4% to 4.0% more; over its random inputs 0.5% to 0.6% fewer.
- No `Compress` and `Decompress`, no `bufread`, no `read::GzEncoder`, `read::MultiGzDecoder` or `write::GzDecoder`, and no
  choice of header fields.
- Damaged streams are judged as zlib-rs does. flate2's other backend, miniz_oxide, differs in places.
- x86-64 Linux is the only platform that was tested.

## Credits

MIT, see `LICENSE`. The compressor, decompressor and checksums were written for this crate. The API and the error
messages follow flate2 by Alex Crichton, whose notice is in `NOTICE`. The long CRC-32 uses the idea of the Chorba
algorithm.
