import test from "node:test";
import assert from "node:assert/strict";
import { AudioMixer } from "./audio.mjs";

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
