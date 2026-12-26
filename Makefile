TARGET := wasm32-unknown-unknown
WASM := target/$(TARGET)/release/antics_wasm.wasm
STATIC := crates/wasm/static
OPT_WASM := $(STATIC)/antics.wasm

.PHONY: build opt serve preview size test smoke clean

build:
	cargo build --release --target $(TARGET) -p antics-wasm

opt: build
	wasm-opt -Oz --strip-debug --enable-bulk-memory $(WASM) -o $(OPT_WASM)

serve:
	python3 -m http.server -d $(STATIC) 8000

preview: opt
	rm -rf local/preview
	mkdir -p local/preview/resources
	cp $(STATIC)/index.html $(STATIC)/main.js $(STATIC)/canvas.js $(STATIC)/audio.js $(STATIC)/antics.wasm local/preview/
	cp resources/RESOURCE.MAP resources/RESOURCE.001 local/preview/resources/
	python3 -m http.server -d local/preview 8000

size: opt
	@wc -c $(OPT_WASM) $(STATIC)/index.html $(STATIC)/main.js $(STATIC)/canvas.js $(STATIC)/audio.js

test:
	cargo test -p antics-assets -p antics-runtime

smoke: opt
	@test -d ../castaway/local/resources/wave || python3 ../castaway/tools/extract_waves.py
	node crates/wasm/smoke.mjs

clean:
	cargo clean
	rm -f $(OPT_WASM)
