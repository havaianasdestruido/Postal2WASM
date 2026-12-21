export async function mountVfsAssets(glue, buildInfo, host = globalThis) {
  const entries = [];
  const manifestUrl = buildInfo?.assets?.assetsManifest;
  if (manifestUrl) {
    const response = await host.fetch(manifestUrl, { cache: "no-cache" });
    if (!response.ok) throw new Error(`Asset manifest: HTTP ${response.status}`);
    const manifest = await response.json();
    if (manifest.version !== 1 || !Array.isArray(manifest.assets)) {
      throw new Error("Invalid UE2 asset manifest");
    }
    entries.push(...manifest.assets);
  }
  const manifestPaths = new Set(entries.map((entry) => entry.path));
  for (const url of buildInfo?.assets?.scripts || []) {
    if (!manifestPaths.has(url)) entries.push({ path: url, url: `./${url}` });
  }
  if (entries.length && typeof glue.postal2_mount_asset !== "function") {
    throw new Error("Runtime is missing postal2_mount_asset");
  }
  for (const entry of entries) {
    if (typeof entry.path !== "string" || typeof entry.url !== "string") {
      throw new Error("Invalid asset manifest entry");
    }
    let bytes = null;
    if (entry.sha256 && host.navigator?.storage?.getDirectory) {
      try {
        const root = await host.navigator.storage.getDirectory();
        const dir = await root.getDirectoryHandle("postal2-assets", { create: false });
        const file = await dir.getFileHandle(entry.path.replace(/\//g, "_"), { create: false });
        bytes = new Uint8Array(await (await file.getFile()).arrayBuffer());
      } catch {
        // First visit: read the same-origin package below.
      }
    }
    if (!bytes) {
      const response = await host.fetch(entry.url, { cache: "force-cache" });
      if (!response.ok) throw new Error(`Asset ${entry.path}: HTTP ${response.status}`);
      bytes = new Uint8Array(await response.arrayBuffer());
    }
    if (entry.size !== undefined && bytes.byteLength !== entry.size) {
      throw new Error(`Invalid size for ${entry.path}`);
    }
    if (entry.sha256) {
      const digest = Array.from(new Uint8Array(await host.crypto.subtle.digest("SHA-256", bytes)))
        .map((byte) => byte.toString(16).padStart(2, "0")).join("");
      if (digest !== entry.sha256) throw new Error(`Integrity check failed for ${entry.path}`);
    }
    glue.postal2_mount_asset(entry.path, bytes);
  }
}
