import test from "node:test";
import assert from "node:assert/strict";
import { installKeyboardLock } from "./keyboard_lock.mjs";

function setup(lock) {
  const document = new EventTarget();
  const window = new EventTarget();
  let releases = 0;
  const navigator = { keyboard: { lock, unlock() { releases++; } } };
  const host = installKeyboardLock({ document, window, navigator, enabled: true });
  return { document, window, host, releases: () => releases };
}
const tick = () => new Promise(resolve => setImmediate(resolve));

test("locks only the fullscreen canvas and releases on exit", async () => {
  let keys;
  const { document, host, releases } = setup(async list => { keys = list; });
  document.fullscreenElement = { id: "other" };
  document.dispatchEvent(new Event("fullscreenchange"));
  await tick();
  assert.equal(keys, undefined);
  document.fullscreenElement = { id: "canvas" };
  document.dispatchEvent(new Event("fullscreenchange"));
  await tick();
  assert.ok(keys.includes("KeyW"));
  assert.ok(!keys.includes("Escape"));
  document.fullscreenElement = null;
  document.dispatchEvent(new Event("fullscreenchange"));
  assert.equal(releases(), 1);
  host.dispose();
});

test("denial is harmless", async () => {
  const { document, host } = setup(async () => { throw Error("denied"); });
  document.fullscreenElement = { id: "canvas" };
  document.dispatchEvent(new Event("fullscreenchange"));
  await tick();
  host.dispose();
});

test("pending lock is released after disposal", async () => {
  let resolve;
  const { document, host, releases } = setup(() => new Promise(r => { resolve = r; }));
  document.fullscreenElement = { id: "canvas" };
  document.dispatchEvent(new Event("fullscreenchange"));
  host.dispose();
  resolve();
  await tick();
  assert.equal(releases(), 1);
});
