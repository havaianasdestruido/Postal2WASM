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

function wave(bits, samples) {
  const width = bits / 8, size = samples.length * width;
  const bytes = new ArrayBuffer(44 + size + (size & 1));
  const view = new DataView(bytes);
  const tag = (p, s) => [...s].forEach((ch, i) => view.setUint8(p + i, ch.charCodeAt(0)));
  tag(0, "RIFF"); view.setUint32(4, bytes.byteLength - 8, true); tag(8, "WAVE");
  tag(12, "fmt "); view.setUint32(16, 16, true); view.setUint16(20, 1, true);
  view.setUint16(22, 1, true); view.setUint32(24, 22050, true);
  view.setUint32(28, 22050 * width, true); view.setUint16(32, width, true);
  view.setUint16(34, bits, true); tag(36, "data"); view.setUint32(40, size, true);
  samples.forEach((sample, i) => {
    for (let b = 0; b < width; b++) view.setUint8(44 + i * width + b, sample >> (8 * b) & 255);
  });
  return bytes;
}

test("decodes integer PCM and rejects malformed or compressed WAVE", () => {
  const ctx = context();
  ctx.createBuffer = (channels, frames, rate) => {
    const data = Array.from({ length: channels }, () => new Float32Array(frames));
    return { rate, getChannelData: c => data[c] };
  };
  const mixer = new AudioMixer(ctx);
  for (const [bits, samples, expected] of [
    [8, [0, 128], [-1, 0]], [16, [-32768, 0], [-1, 0]],
    [24, [-8388608, 0], [-1, 0]], [32, [-2147483648, 0], [-1, 0]],
  ]) {
    const result = mixer.decodePcmWave(wave(bits, samples));
    assert.equal(result.rate, 22050);
    assert.deepEqual([...result.getChannelData(0)], expected);
  }
  const compressed = wave(16, [0]);
  new DataView(compressed).setUint16(20, 3, true);
  assert.throws(() => mixer.decodePcmWave(compressed), /Unsupported/);
  assert.throws(() => mixer.decodePcmWave(wave(16, [0]).slice(0, 45)), /RIFF/);
});

test("plays decoded OGG through browser decoding and PCM WAVE through the strict decoder", async () => {
  const ctx = context();
  ctx.createBuffer = (channels, frames, rate) => {
    const samples = Array.from({ length: channels }, () => new Float32Array(frames));
    return { channels, frames, rate, getChannelData: channel => samples[channel] };
  };
  let compressedDecodeCalls = 0;
  ctx.decodeAudioData = async bytes => { compressedDecodeCalls++; return { encoded: bytes }; };
  const mixer = new AudioMixer(ctx);
  const ogg = new ArrayBuffer(4);
  new Uint8Array(ogg).set([0x4f, 0x67, 0x67, 0x53]);
  const oggSource = await mixer.playEncoded(ogg, { category: "music", loop: true });
  assert.equal(compressedDecodeCalls, 1);
  assert.equal(oggSource.loop, true);
  assert.equal(oggSource.buffer.encoded.byteLength, 4);
  const wavSource = await mixer.playEncoded(wave(16, [0]), { category: "sfx" });
  assert.equal(wavSource.buffer.channels, 1);
  assert.equal(wavSource.buffer.frames, 1);
  await assert.rejects(mixer.playEncoded(new Uint8Array(4)), /ArrayBuffer/);
});
