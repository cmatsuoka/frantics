import { Presenter } from "./canvas.js";

// Preview-only list of shipped scene records; the runtime will discover
// content through the archive/tables rather than this hardcoded list.
const SCR_RECORDS = [
  "NIGHT.SCR", "OCEAN00.SCR", "OCEAN01.SCR", "OCEAN02.SCR", "INTRO.SCR",
  "JOFFICE.SCR", "ISLAND2.SCR", "ISLETEMP.SCR", "THEEND.SCR", "SUZBEACH.SCR",
];
const PALETTE_RECORD = "JOHNCAST.PAL";

const statusEl = document.getElementById("status");
const buttonsEl = document.getElementById("buttons");
const presenter = new Presenter(document.getElementById("screen"));

function setStatus(text) {
  statusEl.textContent = text;
}

// Try each candidate path relative to the page; `make preview` serves the
// resources under `resources/`, while serving the repo root uses the
// `../../../resources/` fallback.
async function loadBytes(candidates) {
  let lastError;
  for (const relative of candidates) {
    const response = await fetch(new URL(relative, document.baseURI));
    if (response.ok) return new Uint8Array(await response.arrayBuffer());
    lastError = new Error(`${relative}: HTTP ${response.status}`);
  }
  throw lastError;
}

// Copy bytes into a wasm allocation and return its linear-memory address.
function upload(wasm, memory, bytes) {
  const ptr = wasm.antics_alloc(bytes.length);
  if (ptr === 0) throw new Error("alloc failed");
  new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
  return ptr;
}

// Pass a UTF-8 record name to a wasm function that takes (ptr, len).
function callName(wasm, memory, fn, name) {
  const bytes = new TextEncoder().encode(name);
  const ptr = upload(wasm, memory, bytes);
  try {
    return fn(ptr, bytes.length);
  } finally {
    wasm.antics_free(ptr, bytes.length);
  }
}

// Present only when the runtime marked dirty rects since the last frame.
function present(wasm, memory) {
  if (wasm.antics_dirty_count() === 0) return;
  presenter.present(
    memory,
    wasm.antics_fb_ptr(),
    wasm.antics_fb_width(),
    wasm.antics_fb_height(),
    wasm.antics_palette_ptr(),
  );
  wasm.antics_dirty_clear();
}

async function main() {
  const response = await fetch("antics.wasm");
  const { instance } = await WebAssembly.instantiateStreaming(response);
  const wasm = instance.exports;
  const memory = wasm.memory;
  if (!memory) throw new Error("wasm memory not exported");

  // Upload the archive as two blobs; `antics_set_archive` copies the payloads
  // into Rust-owned Vecs, so the upload buffers are freed immediately after.
  const map = await loadBytes(["resources/RESOURCE.MAP", "../../../resources/RESOURCE.MAP"]);
  const data = await loadBytes(["resources/RESOURCE.001", "../../../resources/RESOURCE.001"]);
  const mapPtr = upload(wasm, memory, map);
  const dataPtr = upload(wasm, memory, data);
  let code = wasm.antics_set_archive(mapPtr, map.length, dataPtr, data.length);
  wasm.antics_free(mapPtr, map.length);
  wasm.antics_free(dataPtr, data.length);
  if (code !== 0) throw new Error(`set_archive failed: ${code}`);

  code = callName(wasm, memory, (p, n) => wasm.antics_load_palette(p, n), PALETTE_RECORD);
  if (code !== 0) throw new Error(`load_palette failed: ${code}`);

  for (const name of SCR_RECORDS) {
    const button = document.createElement("button");
    button.textContent = name.replace(".SCR", "");
    button.addEventListener("click", () => {
      try {
        const result = callName(wasm, memory, (p, n) => wasm.antics_draw_scr(p, n), name);
        if (result !== 0) {
          setStatus(`${name}: error ${result}`);
          return;
        }
        present(wasm, memory);
        setStatus(`${name} — 640×480 stage, top-anchored (uncovered rows shown black)`);
      } catch (error) {
        setStatus(`${name}: ${error.message}`);
      }
    });
    buttonsEl.appendChild(button);
  }

  const first = callName(wasm, memory, (p, n) => wasm.antics_draw_scr(p, n), "OCEAN00.SCR");
  if (first === 0) {
    present(wasm, memory);
    setStatus("OCEAN00.SCR — 640×480 stage, top-anchored");
  }
}

main().catch((error) => setStatus(`error: ${error.message}`));
