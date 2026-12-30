TARGET := wasm32-unknown-unknown
WASM := target/$(TARGET)/release/antics_wasm.wasm
SETUP_WASM_BUILT := target/$(TARGET)/release/antics_setup.wasm
STATIC := crates/wasm/static
OPT_WASM := $(STATIC)/antics.wasm
SETUP_WASM := $(STATIC)/setup.wasm

.PHONY: build opt serve size test smoke clean

build:
	cargo build --release --target $(TARGET) -p antics-wasm -p antics-setup

opt: build
	wasm-opt -Oz --strip-debug --enable-bulk-memory $(WASM) -o $(OPT_WASM)
	wasm-opt -Oz --strip-debug --enable-bulk-memory $(SETUP_WASM_BUILT) -o $(SETUP_WASM)

serve:
	python3 -m http.server -d $(STATIC) 8000

size: opt
	@wc -c $(OPT_WASM) $(SETUP_WASM) $(STATIC)/index.html $(STATIC)/main.js $(STATIC)/canvas.js $(STATIC)/audio.js

test:
	cargo test -p antics-assets -p antics-runtime -p antics-default-pack -p antics-setup

smoke: opt
	@test -d ../castaway/local/resources/wave || python3 ../castaway/tools/extract_waves.py
	node crates/wasm/smoke.mjs

clean:
	cargo clean
	rm -f $(OPT_WASM) $(SETUP_WASM)
