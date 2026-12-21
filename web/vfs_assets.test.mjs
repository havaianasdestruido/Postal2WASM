import test from "node:test";
import assert from "node:assert/strict";
import { createHash, webcrypto } from "node:crypto";
import { mountVfsAssets } from "./vfs_assets.mjs";

const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");

test("mounts verified map, audio and compiled scripts before game boot", async () => {
  const files = new Map([
    ["./map", Buffer.from("map-bytes")],
    ["./sound", Buffer.from("uax-bytes")],
    ["./scripts/Core.usir.json", Buffer.from("{}")],
  ]);
  const mounted = [];
  const host = {
    crypto: webcrypto,
    fetch: async (url) => ({
      ok: url.endsWith("assets-manifest.json") || files.has(url),
      status: url.endsWith("assets-manifest.json") || files.has(url) ? 200 : 404,
      arrayBuffer: async () => files.get(url),
      json: async () => ({ version: 1, assets: [
        { path: "Maps/Entry.unr", url: "./map", size: 9, sha256: hash(files.get("./map")) },
        { path: "Sounds/Weapons.uax", url: "./sound", size: 9, sha256: hash(files.get("./sound")) },
      ] }),
    }),
  };
  await mountVfsAssets({ postal2_mount_asset: (path, bytes) => mounted.push([path, Buffer.from(bytes)]) }, {
    assets: { assetsManifest: "./assets-manifest.json", scripts: ["scripts/Core.usir.json"] },
  }, host);
  assert.deepEqual(mounted.map(([path]) => path), ["Maps/Entry.unr", "Sounds/Weapons.uax", "scripts/Core.usir.json"]);
  assert.equal(mounted[0][1].toString(), "map-bytes");
  assert.equal(mounted[1][1].toString(), "uax-bytes");
});

test("rejects corrupt bytes before passing them to WASM", async () => {
  const host = {
    crypto: webcrypto,
    fetch: async () => ({ ok: true, arrayBuffer: async () => Buffer.from("wrong"), json: async () => ({
      version: 1,
      assets: [{ path: "Maps/Entry.unr", url: "./map", size: 5, sha256: "0".repeat(64) }],
    }) }),
  };
  let mounted = false;
  await assert.rejects(mountVfsAssets({ postal2_mount_asset: () => { mounted = true; } }, {
    assets: { assetsManifest: "./assets-manifest.json" },
  }, host), /Integrity check failed/);
  assert.equal(mounted, false);
});
