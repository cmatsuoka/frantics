#!/usr/bin/env node
// WASM smoke test: instantiate the module in node, load the shipped
// archive fixtures, tick a fixed virtual clock, and assert the ABI
// contract end to end — dirty rectangles on init and during ticks, the
// sound queue draining sting/TTM events, the settings block, and the
// debug status block. Exits 0 on success, 1 on any failed assertion.
//
// Fixtures: resources/RESOURCE.MAP + RESOURCE.001 from this repo and the
// 23 extracted WAVESFX images (default ../castaway/local/resources/wave,
// override with ANTICS_WAVE_DIR — see Makefile `smoke`).

import { readFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const TICK_MS = 50;
const MAX_TICKS = 3000; // 150 s of virtual time
const TICK_ERROR = 0x8000_0000;

const failures = [];
function check(ok, message) {
  if (!ok) failures.push(message);
}

const wasmBytes = await readFile(path.join(root, "crates/wasm/static/antics.wasm"));
const { instance } = await WebAssembly.instantiate(wasmBytes);
const wasm = instance.exports;
const memory = wasm.memory;
if (!memory) throw new Error("wasm memory not exported");

function upload(bytes) {
  const ptr = wasm.antics_alloc(bytes.length);
  if (!ptr) throw new Error(`alloc(${bytes.length}) failed`);
  new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
  return ptr;
}

function free(ptr, len) {
  wasm.antics_free(ptr, len);
}

function u32At(ptr, count) {
  return Array.from(new Uint32Array(memory.buffer, ptr, count));
}

// Archive fixtures.
const map = await readFile(path.join(root, "resources/RESOURCE.MAP"));
const data = await readFile(path.join(root, "resources/RESOURCE.001"));
const mapPtr = upload(map);
const dataPtr = upload(data);
let code = wasm.antics_set_archive(mapPtr, map.length, dataPtr, data.length);
free(mapPtr, map.length);
free(dataPtr, data.length);
check(code === 0, `set_archive failed: ${code}`);

// Default pack content tables, served beside the module in the shell.
const defaultTables = await readFile(path.join(root, "crates/wasm/static/default-tables.atbl"));
const tablesPtr = upload(defaultTables);
code = wasm.antics_set_default_tables(tablesPtr, defaultTables.length);
free(tablesPtr, defaultTables.length);
check(code === 0, `set_default_tables failed: ${code}`);

// WAVE fixtures (ids 1..=25; shipped image lacks 11 and 13).
const waveDir = process.env.ANTICS_WAVE_DIR
  ?? path.join(root, "..", "castaway", "local", "resources", "wave");
let waves = 0;
for (let id = 1; id <= 25; id += 1) {
  const file = path.join(waveDir, `WAVESFX${id}.wav`);
  if (!existsSync(file)) continue;
  const wave = await readFile(file);
  const ptr = upload(wave);
  code = wasm.antics_set_wave(id, ptr, wave.length);
  free(ptr, wave.length);
  check(code === 0, `set_wave(${id}) failed: ${code}`);
  waves += 1;
}
check(waves === 23, `expected 23 wave fixtures, loaded ${waves}`);

// Init with a fixed wall clock and calendar date for determinism.
code = wasm.antics_init(0, 2026, 12, 26, 12, 0);
check(code === 0, `init failed: ${code}`);

// §10.5: non-empty dirty rect on init (intro backdrop present).
const dirtyOnInit = wasm.antics_dirty_count();
check(dirtyOnInit > 0, `dirty rect empty after init (${dirtyOnInit})`);
wasm.antics_dirty_clear();

// Settings block: shipped defaults (background/clouds/waves/sounds on,
// num_days 1, introduction 1, start_time 900).
const settings = u32At(wasm.antics_settings_ptr(), 7);
const defaults = [1, 1, 1, 1, 1, 1, 900];
check(
  settings.every((value, i) => value === defaults[i]),
  `settings block ${JSON.stringify(settings)} != ${JSON.stringify(defaults)}`,
);

// Tick a fixed virtual clock; every tick must succeed, at least one tick
// must present dirty rectangles, and the sound queue must deliver at
// least one sting/TTM event with a valid id.
let now = 0;
let dirtyTicks = 0;
let maxDirty = 0;
const soundIds = [];
let ticks = 0;
for (; ticks < MAX_TICKS; ticks += 1) {
  const flags = wasm.antics_tick(now);
  now += TICK_MS;
  if (flags & TICK_ERROR) {
    failures.push(`tick ${ticks} failed: error ${flags & 0xff}`);
    break;
  }
  const dirty = wasm.antics_dirty_count();
  if (dirty > 0) {
    dirtyTicks += 1;
    maxDirty = Math.max(maxDirty, dirty);
    wasm.antics_dirty_clear();
  }
  for (let id = wasm.antics_sound_pop(); id >= 0; id = wasm.antics_sound_pop()) {
    soundIds.push(id);
  }
  if (soundIds.length > 0 && dirtyTicks >= 2) break;
}
check(dirtyTicks > 0, `no dirty rectangles across ${ticks} ticks`);
check(soundIds.length > 0, `sound queue stayed empty across ${ticks} ticks`);
check(
  soundIds.every((id) => id >= 1 && id <= 25),
  `sound ids out of range: ${JSON.stringify(soundIds)}`,
);

// Debug status block: playlist built, show advancing, frame counter up.
const debug = u32At(wasm.antics_debug_ptr(), 13);
const [scene, band, , pendingBand, , playlistLen, , , frameCounter, , , rebuilds, steps] = debug;
check(playlistLen > 0, `playlist empty after ${ticks} ticks`);
check(steps > 0, `step count did not advance`);
check(rebuilds >= 1, `show never rebuilt`);

const summary = {
  ticks,
  dirtyOnInit,
  dirtyTicks,
  maxDirty,
  sounds: soundIds,
  scene,
  band,
  pendingBand,
  playlistLen,
  frameCounter,
  rebuilds,
  steps,
  waves,
};
console.log(JSON.stringify(summary, null, 2));

if (failures.length > 0) {
  for (const failure of failures) console.error(`FAIL: ${failure}`);
  process.exit(1);
}
console.log("smoke ok");
