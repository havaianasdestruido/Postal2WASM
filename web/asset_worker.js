/* Worker dedicado para I/O, validacao SHA-256 e cache local (OPFS/CacheStorage) dos assets embarcados. */
"use strict";

const ASSET_CACHE_NAME = "postal2-assets-v1";

async function sha256Hex(buffer) {
  const hash = await crypto.subtle.digest("SHA-256", buffer);
  return Array.from(new Uint8Array(hash))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

async function readFromOpfs(name) {
  if (!navigator.storage || !navigator.storage.getDirectory) return null;
  try {
    const root = await navigator.storage.getDirectory();
    const dir = await root.getDirectoryHandle("postal2-assets", { create: false });
    const fh = await dir.getFileHandle(name.replace(/\//g, "_"), { create: false });
    const file = await fh.getFile();
    return await file.arrayBuffer();
  } catch {
    return null;
  }
}

async function writeToOpfs(name, buffer) {
  if (!navigator.storage || !navigator.storage.getDirectory) return;
  try {
    const root = await navigator.storage.getDirectory();
    const dir = await root.getDirectoryHandle("postal2-assets", { create: true });
    const fh = await dir.getFileHandle(name.replace(/\//g, "_"), { create: true });
    const writable = await fh.createWritable();
    await writable.write(buffer);
    await writable.close();
  } catch {
    // Fallback silencioso para CacheStorage
  }
}

async function fetchWithProgress(url, onChunk) {
  const res = await fetch(url, { cache: "no-cache" });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} ao baixar ${url}`);
  }
  const total = Number(res.headers.get("content-length") || 0);
  if (!res.body || !res.body.getReader) {
    const buf = await res.arrayBuffer();
    onChunk(buf.byteLength, total || buf.byteLength);
    return buf;
  }
  const reader = res.body.getReader();
  const chunks = [];
  let loaded = 0;
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks.push(value);
    loaded += value.byteLength;
    onChunk(loaded, total || loaded);
  }
  const out = new Uint8Array(loaded);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.byteLength;
  }
  return out.buffer;
}

self.onmessage = async (event) => {
  const { type, manifestUrl } = event.data || {};
  if (type !== "sync") return;

  try {
    const mRes = await fetch(manifestUrl || "./assets-manifest.json", { cache: "no-cache" });
    if (!mRes.ok) {
      self.postMessage({ type: "ready", downloaded: 0 });
      return;
    }
    const manifest = await mRes.json();
    const entries = Array.isArray(manifest.assets) ? manifest.assets : [];
    const totalBytes = entries.reduce((acc, e) => acc + (e.size || 0), 0);
    let completedBytes = 0;
    let downloadedCount = 0;
    const cache = typeof caches !== "undefined" ? await caches.open(ASSET_CACHE_NAME) : null;

    for (const entry of entries) {
      let buf = await readFromOpfs(entry.path);
      if (!buf && cache) {
        const cached = await cache.match(entry.url);
        if (cached) buf = await cached.arrayBuffer();
      }

      if (buf) {
        if (entry.sha256) {
          const hex = await sha256Hex(buf);
          if (hex !== entry.sha256) {
            buf = null;
          }
        }
      }

      if (!buf) {
        downloadedCount += 1;
        buf = await fetchWithProgress(entry.url, (loaded, fileTotal) => {
          self.postMessage({
            type: "progress",
            file: entry.path,
            loaded: completedBytes + loaded,
            total: totalBytes || completedBytes + fileTotal,
          });
        });

        if (entry.size && buf.byteLength !== entry.size) {
          throw new Error(`Tamanho invalido para ${entry.path}: esperado ${entry.size}, obtido ${buf.byteLength}`);
        }
        if (entry.sha256) {
          const hex = await sha256Hex(buf);
          if (hex !== entry.sha256) {
            throw new Error(`Integridade falhou para ${entry.path} (SHA-256 divergente)`);
          }
        }

        await writeToOpfs(entry.path, buf);
        if (cache) {
          await cache.put(entry.url, new Response(buf));
        }
      }

      completedBytes += entry.size || buf.byteLength;
    }

    self.postMessage({ type: "ready", downloaded: downloadedCount });
  } catch (err) {
    self.postMessage({
      type: "error",
      message: err && err.message ? err.message : String(err),
    });
  }
};
