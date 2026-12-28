# A Freshly Remade Antics implementation

A clean-room Rust reimplementation of the *Screen Antics: Johnny Castaway*
runtime. The primary target is a browser build using WebAssembly and Canvas2D.

The runtime is a generic SCRANTIC engine driven by resource data rather than
hardcoded Johnny Castaway content. The shipped resources act as the default
resource pack, and modified or newly authored packs can run on the same engine.

## Project layout

- `crates/assets` — archive, image, animation, wave, and INI loaders/writers
  plus an editable resource store.
- `crates/runtime` — deterministic scheduler, RNG, TTM/ADS interpreters, scene
  composition, and indexed framebuffer rendering.
- `crates/wasm` — WebAssembly ABI and the browser preview shell.
- `crates/setup` — setup-only WebAssembly module with a streaming zip reader
  used to import the resource archive.

The core crates are `no_std` (with `alloc`) and use no external Rust crates.
Resource loading is kept separate from execution, and graphics output is
decoupled from the presenter.

## Building and running

Prerequisites: Rust with the `wasm32-unknown-unknown` target, `wasm-opt`, and
Python 3 for the local static file server.

```sh
rustup target add wasm32-unknown-unknown
make test       # run assets and runtime tests
make build      # build the release wasm module
make opt        # build and optimize into crates/wasm/static/antics.wasm
make serve      # serve crates/wasm/static on port 8000
make size       # report artifact sizes
```

The original game resources are not included in the repository. On first run,
the browser preview asks for `RESOURCE.MAP` and `RESOURCE.001` (or a zip
containing them), or downloads and extracts the archive from archive.org on
demand. The imported resources are kept in browser storage.
