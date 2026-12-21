import test from "node:test";
import assert from "node:assert/strict";
import { BrowserInput } from "../web/input.mjs";

function setup() {
  globalThis.window = new EventTarget();
  globalThis.document = new EventTarget();
  document.exitPointerLock = () => { document.pointerLockElement = null; };
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: {} });
  const canvas = { requestPointerLock: async () => { document.pointerLockElement = canvas; } };
  const input = new BrowserInput(canvas, { sensitivity: 2, invertY: true });
  function send(target, type, props = {}) {
    const event = new Event(type, { cancelable: true });
    Object.assign(event, props);
    target.dispatchEvent(event);
    return event;
  }
  return { canvas, input, send };
}

test("physical keys and scaled inverted motion reset per sample", async () => {
  const { input, send } = setup();
  send(window, "keydown", { code: "KeyW" });
  assert.equal(input.sample().keys.size, 0);
  await input.lock();
  assert.equal(send(window, "keydown", { code: "KeyW" }).defaultPrevented, true);
  send(document, "mousemove", { movementX: 3, movementY: 4 });
  const sample = input.sample();
  assert.deepEqual([...sample.keys], ["KeyW"]);
  assert.equal(sample.dx, 6);
  assert.equal(sample.dy, -8);
  assert.equal(input.sample().dx, 0);
  send(window, "keyup", { code: "KeyW" });
  assert.equal(input.sample().keys.size, 0);
  input.dispose();
});

test("blur clears held input and disposal removes listeners", async () => {
  const { input, send } = setup();
  await input.lock();
  send(window, "keydown", { code: "KeyA" });
  send(window, "blur");
  assert.equal(input.sample().keys.size, 0);
  input.dispose();
  send(window, "keydown", { code: "KeyA" });
  assert.equal(input.sample().keys.size, 0);
});

test("keyboard lock requires fullscreen and handles rejection", async () => {
  const { input } = setup();
  Object.defineProperty(navigator, "keyboard", { value: { lock: async () => { throw Error(); } } });
  assert.equal(await input.lockKeyboard(), false);
  document.fullscreenElement = {};
  assert.equal(await input.lockKeyboard(), false);
  input.dispose();
});
