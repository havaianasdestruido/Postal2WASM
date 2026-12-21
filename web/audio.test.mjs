import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { AudioMixer, installAudioHost } from "./audio.mjs";

function context() {
  const node = () => ({
    gain: { value: 1 }, connections: [],
    connect(n) { this.connections.push(n); },
    disconnect() { this.disconnected = true; },
  });
  return {
    destination: {}, state: "suspended",
    createGain: node, createConvolver: node,
    createPanner() { return { ...node(), setPosition(...p) { this.position = p; } }; },
    createBufferSource() { return { ...node(), start() { this.started = true; } }; },
    async resume() { this.state = "running"; },
    async decodeAudioData(bytes) { return bytes; },
  };
}

test("mixes categories, clamps volume and validates inputs", () => {
  const mixer = new AudioMixer(context());
  mixer.volume("music", 2);
  assert.equal(mixer.buses.get("music").gain.value, 1);
  mixer.volume("voice", -1);
  assert.equal(mixer.buses.get("voice").gain.value, 0);
  assert.throws(() => mixer.volume("unknown", 1), RangeError);
  assert.throws(() => mixer.volume("sfx", NaN), RangeError);
  assert.throws(() => mixer.play({}, { category: "unknown" }), RangeError);
});

test("positional playback, looping and cleanup", () => {
  const mixer = new AudioMixer(context());
  const source = mixer.play({}, { position: [1, 2, 3], loop: true });
  assert.equal(source.started, true);
  assert.equal(source.loop, true);
  const panner = source.connections[0];
  assert.deepEqual(panner.position, [1, 2, 3]);
  source.onended();
  assert.ok(source.disconnected && panner.disconnected);
});

test("zone, resume and non-destructive decode", async () => {
  const ctx = context();
  const mixer = new AudioMixer(ctx);
  const impulse = {};
  mixer.zone(impulse, 0.5);
  assert.equal(mixer.reverb.buffer, impulse);
  assert.equal(mixer.wet.gain.value, 0.5);
  mixer.zone(null);
  assert.equal(mixer.wet.gain.value, 0);
  await mixer.resume();
  assert.equal(ctx.state, "running");
  const bytes = new ArrayBuffer(4);
  assert.notEqual(await mixer.decode(bytes), bytes);
});

test("host creates audio only after gesture and removes listeners", () => {
  const events = new Map();
  const target = {
    addEventListener: (key, fn) => events.set(key, fn),
    removeEventListener: key => events.delete(key),
    AudioContext: class {
      constructor() { Object.assign(this, context()); }
      async close() {}
    },
  };
  const host = installAudioHost(target);
  assert.equal(host.mixer, null);
  events.get("pointerdown")();
  assert.ok(host.mixer);
  host.dispose();
  assert.equal(events.size, 0);
  assert.equal(host.mixer, null);
});

test("worklet streams planar PCM across render blocks", () => {
  let Processor;
  runInNewContext(readFileSync(new URL("./pcm-worklet.js", import.meta.url), "utf8"), {
    AudioWorkletProcessor: class { constructor() { this.port = {}; } },
    registerProcessor: (_, cls) => { Processor = cls; },
    sampleRate: 48000, Float32Array,
  });
  const processor = new Processor();
  processor.port.onmessage({ data: { type: "pcm", channels: [Float32Array.of(1, 2, 3)] } });
  const block = [new Float32Array(2), new Float32Array(2)];
  processor.process([], [block]);
  assert.deepEqual([...block[1]], [1, 2]);
  const next = [new Float32Array(2)];
  processor.process([], [next]);
  assert.deepEqual([...next[0]], [3, 0]);
  assert.equal(processor.frames, 0);
});
