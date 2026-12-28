const ARCHIVE_URL =
  "https://archive.org/cors/johnny-castaway-screensaver/scrantic-run.zip";
const TARGETS = ["RESOURCE.MAP", "RESOURCE.001"];
const DB_NAME = "antics";
const STORE = "resources";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

let setupModule = null;

function openDatabase() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(DB_NAME, 1);
    request.onupgradeneeded = () => {
      request.result.createObjectStore(STORE);
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

export async function loadStoredResources() {
  let db;
  try {
    db = await openDatabase();
  } catch {
    return null;
  }
  try {
    const [map, data] = await Promise.all([
      requestValue(db, "map"),
      requestValue(db, "data"),
    ]);
    if (!map || !data) return null;
    return {
      map: asBytes(map),
      data: asBytes(data),
    };
  } catch {
    return null;
  } finally {
    db.close();
  }
}

export async function clearStoredResources() {
  const db = await openDatabase();
  try {
    await new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, "readwrite");
      tx.objectStore(STORE).clear();
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

async function storeResources(map, data) {
  const db = await openDatabase();
  try {
    await new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, "readwrite");
      const store = tx.objectStore(STORE);
      store.put(map, "map");
      store.put(data, "data");
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error);
    });
  } finally {
    db.close();
  }
}

function requestValue(db, key) {
  return new Promise((resolve, reject) => {
    const request = db.transaction(STORE, "readonly").objectStore(STORE).get(key);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

function asBytes(value) {
  if (value instanceof Uint8Array) return value;
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  return new Uint8Array(value);
}

async function loadSetupModule() {
  if (!setupModule) {
    setupModule = (async () => {
      const response = await fetch("setup.wasm");
      const { instance } = await WebAssembly.instantiateStreaming(response);
      const wasm = instance.exports;
      if (!wasm.memory) throw new Error("setup wasm memory not exported");
      return { wasm, memory: wasm.memory };
    })();
  }
  return setupModule;
}

function upload(wasm, memory, bytes) {
  if (bytes.length === 0) return 0;
  const ptr = wasm.antics_setup_alloc(bytes.length);
  if (ptr === 0) throw new Error("setup alloc failed");
  new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
  return ptr;
}

function free(wasm, ptr, len) {
  wasm.antics_setup_free(ptr, len);
}

async function validateArchive(map, data) {
  const { wasm, memory } = await loadSetupModule();
  const mapPtr = upload(wasm, memory, map);
  const dataPtr = upload(wasm, memory, data);
  const code = wasm.antics_setup_validate_archive(
    mapPtr, map.length, dataPtr, data.length,
  );
  free(wasm, mapPtr, map.length);
  free(wasm, dataPtr, data.length);
  return code === 0;
}

async function extractZipStream(stream, totalBytes, report) {
  const { wasm, memory } = await loadSetupModule();
  wasm.antics_setup_reset();
  for (const name of TARGETS) {
    const bytes = encoder.encode(name);
    const ptr = upload(wasm, memory, bytes);
    const code = wasm.antics_setup_want(ptr, bytes.length);
    free(wasm, ptr, bytes.length);
    if (code !== 0) throw new Error(`setup want failed: ${code}`);
  }

  const reader = stream.getReader();
  let received = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value.length === 0) continue;
      const ptr = upload(wasm, memory, value);
      const code = wasm.antics_setup_feed(ptr, value.length);
      free(wasm, ptr, value.length);
      if (code !== 0) throw new Error(`zip decode failed: ${code}`);
      received += value.length;
      report(received, totalBytes);
      if (wasm.antics_setup_complete() === 1) break;
    }
  } finally {
    try {
      await reader.cancel();
    } catch {
    }
  }

  const found = {};
  const count = wasm.antics_setup_entry_count();
  for (let index = 0; index < count; index += 1) {
    const namePtr = wasm.antics_setup_entry_name_ptr(index);
    const nameLen = wasm.antics_setup_entry_name_len(index);
    const name = decoder.decode(new Uint8Array(memory.buffer, namePtr, nameLen));
    const base = name.split(/[\\/]/).pop().toUpperCase();
    if (!TARGETS.includes(base)) continue;
    const dataPtr = wasm.antics_setup_entry_data_ptr(index);
    const dataLen = wasm.antics_setup_entry_data_len(index);
    found[base] = new Uint8Array(memory.buffer, dataPtr, dataLen).slice();
  }
  const finish = wasm.antics_setup_finish();
  if (finish !== 0) {
    const missing = TARGETS.filter((name) => !found[name]);
    if (missing.length > 0 && finish === -4) {
      throw new Error(`${missing.join(" and ")} not found in archive`);
    }
    if (missing.length > 0) {
      throw new Error(`zip ended before ${missing.join(" and ")} (error ${finish})`);
    }
    throw new Error(`zip extraction failed: ${finish}`);
  }
  return { map: found["RESOURCE.MAP"], data: found["RESOURCE.001"] };
}

function formatBytes(value) {
  if (value >= 1024 * 1024) return `${(value / (1024 * 1024)).toFixed(1)} MB`;
  if (value >= 1024) return `${(value / 1024).toFixed(0)} KB`;
  return `${value} B`;
}

export function showSetup(onReady) {
  const panel = document.getElementById("setup");
  const status = document.getElementById("setup-status");
  const filesInput = document.getElementById("setup-files");
  const archiveButton = document.getElementById("setup-archive");
  panel.hidden = false;

  let busy = false;
  const run = async (fn) => {
    if (busy) return;
    busy = true;
    filesInput.disabled = true;
    archiveButton.disabled = true;
    try {
      await fn();
    } catch (error) {
      status.textContent = `error: ${error.message}`;
    } finally {
      busy = false;
      filesInput.disabled = false;
      archiveButton.disabled = false;
    }
  };

  const report = (received, total) => {
    const percent = total ? ` (${Math.min(100, Math.round(received / total * 100))}%)` : "";
    status.textContent = `Downloading archive… ${formatBytes(received)}${percent}`;
  };

  const install = async (map, data) => {
    status.textContent = "Validating resources…";
    if (!(await validateArchive(map, data))) {
      throw new Error("not a valid SCRANTIC resource archive");
    }
    try {
      await storeResources(map, data);
      status.textContent = "Resources installed.";
    } catch {
      status.textContent = "Resources imported; browser storage unavailable.";
    }
    panel.hidden = true;
    onReady({ map, data });
  };

  filesInput.onchange = () => {
    const files = Array.from(filesInput.files ?? []);
    filesInput.value = "";
    if (files.length === 0) return;
    run(async () => {
      if (files.length === 1 && /\.zip$/i.test(files[0].name)) {
        status.textContent = "Extracting archive…";
        const file = files[0];
        const { map, data } = await extractZipStream(
          file.stream(), file.size, report,
        );
        await install(map, data);
        return;
      }
      const byName = {};
      for (const file of files) {
        const base = file.name.split(/[\\/]/).pop().toUpperCase();
        byName[base] = new Uint8Array(await file.arrayBuffer());
      }
      const map = byName["RESOURCE.MAP"];
      const data = byName["RESOURCE.001"];
      if (!map || !data) {
        throw new Error("select RESOURCE.MAP and RESOURCE.001, or a .zip");
      }
      await install(map, data);
    });
  };

  archiveButton.onclick = () =>
    run(async () => {
      status.textContent = "Downloading archive…";
      const response = await fetch(ARCHIVE_URL);
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      if (!response.body) throw new Error("streaming response unavailable");
      const total = Number(response.headers.get("Content-Length")) || 0;
      const { map, data } = await extractZipStream(response.body, total, report);
      await install(map, data);
    });
}
