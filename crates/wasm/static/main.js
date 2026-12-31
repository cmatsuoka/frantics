import { Presenter } from "./canvas.js";
import { clearStoredResources, loadStoredResources, showSetup } from "./setup.js";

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
const namesEl = document.getElementById("names");
const presenter = new Presenter(document.getElementById("screen"));
const decoder = new TextDecoder();

let wasm = null;
let memory = null;
let running = false;
let rafHandle = 0;
let virtualNow = 0;
let lastReal = 0;
let lastHud = 0;
let lastNameText = "";

function setStatus(text) {
  statusEl.textContent = text;
}

// Copy bytes into a wasm allocation and return its linear-memory address.
function upload(wasm, memory, bytes) {
  const ptr = wasm.antics_alloc(bytes.length);
  if (ptr === 0) throw new Error("alloc failed");
  new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
  return ptr;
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
  if (type >= 0x01 && type <= 0xfe) return `gag ${type}`;
  return "unknown";
}

function updateNames() {
  const ptr = wasm.antics_names_ptr();
  const len = wasm.antics_names_len();
  let text = "";
  if (len !== 0) {
    const bytes = new Uint8Array(memory.buffer, ptr, len);
    text = decoder.decode(bytes).replaceAll("\n", " | ");
  }
  if (text !== lastNameText) {
    lastNameText = text;
    namesEl.textContent = text;
  }
}

function updateHud() {
  const dbg = new Uint32Array(memory.buffer, wasm.antics_debug_ptr(), DBG.COUNT);
  const len = dbg[DBG.LEN];
  if (len === 0) {
    setStatus("building first playlist…");
  } else {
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
  updateNames();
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
  rafHandle = requestAnimationFrame(frame);
}

function stopRun() {
  running = false;
  cancelAnimationFrame(rafHandle);
}

async function boot({ map, data }) {
  const response = await fetch("antics.wasm");
  const { instance } = await WebAssembly.instantiateStreaming(response);
  wasm = instance.exports;
  memory = wasm.memory;
  if (!memory) throw new Error("wasm memory not exported");

  // Upload the archive as two blobs; `antics_set_archive` copies the payloads
  // into Rust-owned Vecs, so the upload buffers are freed immediately after.
  const mapPtr = upload(wasm, memory, map);
  const dataPtr = upload(wasm, memory, data);
  let code = wasm.antics_set_archive(mapPtr, map.length, dataPtr, data.length);
  wasm.antics_free(mapPtr, map.length);
  wasm.antics_free(dataPtr, data.length);
  if (code !== 0) throw new Error(`set_archive failed: ${code}`);

  // The default pack's content tables, served beside the module; the
  // archive's own TABLES.ATBL record (if any) merges over them.
  const defaultResponse = await fetch("default-tables.atbl");
  if (!defaultResponse.ok) {
    throw new Error(`default tables fetch failed: ${defaultResponse.status}`);
  }
  const defaultTables = new Uint8Array(await defaultResponse.arrayBuffer());
  const tablesPtr = upload(wasm, memory, defaultTables);
  code = wasm.antics_set_default_tables(tablesPtr, defaultTables.length);
  wasm.antics_free(tablesPtr, defaultTables.length);
  if (code !== 0) throw new Error(`set_default_tables failed: ${code}`);

  const now = performance.now();
  virtualNow = now;
  const date = new Date();
  code = wasm.antics_init(
    now, date.getFullYear(), date.getMonth() + 1, date.getDate(),
    date.getHours(), date.getMinutes(),
  );
  if (code !== 0) throw new Error(`init failed: ${code}`);

  updateHud();
  startRun();
}

document.getElementById("change-resources").onclick = async () => {
  stopRun();
  try {
    await clearStoredResources();
  } catch {
  }
  location.reload();
};

async function main() {
  let resources = await loadStoredResources();
  if (!resources) {
    setStatus("resources needed");
    resources = await new Promise((resolve) => showSetup(resolve));
  }
  await boot(resources);
}

main().catch((error) => setStatus(`error: ${error.message}`));
