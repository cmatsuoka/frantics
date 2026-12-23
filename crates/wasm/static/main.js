import { Presenter } from "./canvas.js";

// Preview-only list of shipped scene records; the runtime will discover
// content through the archive/tables rather than this hardcoded list.
const SCR_RECORDS = [
  "NIGHT.SCR", "OCEAN00.SCR", "OCEAN01.SCR", "OCEAN02.SCR", "INTRO.SCR",
  "JOFFICE.SCR", "ISLAND2.SCR", "ISLETEMP.SCR", "THEEND.SCR", "SUZBEACH.SCR",
];

// Layout of the u32 execution status block from antics_debug_ptr().
const DBG = {
  SCENE: 0, BAND: 1, BASE: 2, PENDING: 3, CURSOR: 4, LEN: 5, TYPE: 6,
  RUNNING: 7, FRAME: 8, COOLDOWN: 9, WIPE: 10, REBUILDS: 11, STEPS: 12,
  COUNT: 13,
};

const TICK_ERROR = 0x80000000;
const HUD_INTERVAL_MS = 250;
// Cap the per-frame time step so a backgrounded tab cannot trigger a
// catch-up storm of replayed director steps when it resumes.
const MAX_STEP_MS = 100;

const statusEl = document.getElementById("status");
const buttonsEl = document.getElementById("buttons");
const presenter = new Presenter(document.getElementById("screen"));

let wasm = null;
let memory = null;
let running = false;
let rafHandle = 0;
let virtualNow = 0;
let lastReal = 0;
let lastHud = 0;

const runButton = document.createElement("button");
runButton.textContent = "run";
runButton.addEventListener("click", () => (running ? stopRun() : startRun()));
buttonsEl.appendChild(runButton);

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

function recordLabel(type) {
  if (type === 0xff) return "scene change";
  if (type >= 0x65 && type <= 0x6f) return `gag 0x${type.toString(16)} (stub)`;
  return "unknown";
}

function updateHud() {
  const dbg = new Uint32Array(memory.buffer, wasm.antics_debug_ptr(), DBG.COUNT);
  const len = dbg[DBG.LEN];
  if (len === 0) {
    setStatus("building first playlist…");
    return;
  }
  const pending = dbg[DBG.PENDING] | 0;
  const parts = [
    `scene ${dbg[DBG.SCENE]} band ${dbg[DBG.BAND]}`,
    `record ${dbg[DBG.CURSOR] + 1}/${len} ${recordLabel(dbg[DBG.TYPE])} ` +
      (dbg[DBG.RUNNING] ? "running" : "waiting"),
    `frame ${dbg[DBG.FRAME]} cooldown ${dbg[DBG.COOLDOWN]}`,
    dbg[DBG.WIPE] ? "wipe active" : null,
    pending >= 0 ? `band → ${pending}` : null,
    `shows ${dbg[DBG.REBUILDS]}`,
  ];
  setStatus(parts.filter(Boolean).join(" | "));
}

function frame(real) {
  if (!running) return;
  const elapsed = Math.max(0, Math.min(real - lastReal, MAX_STEP_MS));
  lastReal = real;
  virtualNow += elapsed;
  const flags = wasm.antics_tick(virtualNow);
  if (flags & TICK_ERROR) {
    stopRun();
    setStatus(`tick failed: error ${flags & 0xff}`);
    return;
  }
  present(wasm, memory);
  if (real - lastHud >= HUD_INTERVAL_MS) {
    lastHud = real;
    updateHud();
  }
  rafHandle = requestAnimationFrame(frame);
}

function startRun() {
  if (running) return;
  running = true;
  lastReal = performance.now();
  runButton.textContent = "pause";
  rafHandle = requestAnimationFrame(frame);
}

function stopRun() {
  running = false;
  cancelAnimationFrame(rafHandle);
  runButton.textContent = "run";
}

async function main() {
  const response = await fetch("antics.wasm");
  const { instance } = await WebAssembly.instantiateStreaming(response);
  wasm = instance.exports;
  memory = wasm.memory;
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

  const now = performance.now();
  virtualNow = now;
  const date = new Date();
  code = wasm.antics_init(
    now, date.getFullYear(), date.getMonth() + 1, date.getDate(),
    date.getHours(), date.getMinutes(),
  );
  if (code !== 0) throw new Error(`init failed: ${code}`);

  for (const name of SCR_RECORDS) {
    const button = document.createElement("button");
    button.textContent = name.replace(".SCR", "");
    button.addEventListener("click", () => {
      stopRun();
      try {
        const result = callName(wasm, memory, (p, n) => wasm.antics_draw_scr(p, n), name);
        if (result !== 0) {
          setStatus(`${name}: error ${result}`);
          return;
        }
        present(wasm, memory);
        setStatus(`${name} — paused inspection; press run to resume the show`);
      } catch (error) {
        setStatus(`${name}: ${error.message}`);
      }
    });
    buttonsEl.appendChild(button);
  }

  updateHud();
  startRun();
}

main().catch((error) => setStatus(`error: ${error.message}`));
