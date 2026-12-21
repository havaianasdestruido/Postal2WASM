// Browser audio mixer. Create/resume from a user gesture.
export class AudioMixer {
  constructor(context) {
    this.context = context;
    this.master = context.createGain();
    this.master.connect(context.destination);
    this.buses = new Map();
    for (const name of ["sfx", "voice", "music"]) {
      const gain = context.createGain();
      gain.connect(this.master);
      this.buses.set(name, gain);
    }
    this.reverb = context.createConvolver();
    this.wet = context.createGain();
    this.wet.gain.value = 0;
    this.reverb.connect(this.wet);
    this.wet.connect(this.master);
    for (const bus of this.buses.values()) bus.connect(this.reverb);
  }

  async resume() {
    if (this.context.state === "suspended") await this.context.resume();
  }

  async stream(moduleUrl = new URL("./pcm-worklet.js", import.meta.url)) {
    await this.context.audioWorklet.addModule(moduleUrl);
    const node = new AudioWorkletNode(this.context, "pcm-stream", {
      numberOfInputs: 0, numberOfOutputs: 1, outputChannelCount: [2],
    });
    node.connect(this.buses.get("music"));
    return node;
  }

  async decode(bytes) {
    return this.context.decodeAudioData(bytes.slice(0));
  }

  async playEncoded(bytes, options = {}) {
    if (!(bytes instanceof ArrayBuffer)) throw new TypeError("Audio data must be an ArrayBuffer");
    const riff = bytes.byteLength >= 12 &&
      new DataView(bytes).getUint32(0, false) === 0x52494646;
    const buffer = riff ? this.decodePcmWave(bytes) : await this.decode(bytes);
    return this.play(buffer, options);
  }

  decodePcmWave(bytes) {
    const view = new DataView(bytes);
    const tag = offset => String.fromCharCode(...new Uint8Array(bytes, offset, 4));
    if (view.byteLength < 12 || tag(0) !== "RIFF" || tag(8) !== "WAVE")
      throw new Error("Expected RIFF WAVE");
    const end = view.getUint32(4, true) + 8;
    if (end > view.byteLength || end < 12) throw new Error("Invalid RIFF size");
    let format = null, data = null;
    for (let offset = 12; offset < end;) {
      if (offset + 8 > end) throw new Error("Truncated WAVE chunk");
      const name = tag(offset), size = view.getUint32(offset + 4, true);
      const start = offset + 8;
      if (start + size > end) throw new Error("Truncated WAVE payload");
      if (name === "fmt ") {
        if (size < 16 || format) throw new Error("Invalid WAVE format chunk");
        format = {
          codec: view.getUint16(start, true), channels: view.getUint16(start + 2, true),
          rate: view.getUint32(start + 4, true), align: view.getUint16(start + 12, true),
          bits: view.getUint16(start + 14, true),
        };
      } else if (name === "data") {
        if (data) throw new Error("Multiple WAVE data chunks unsupported");
        data = { start, size };
      }
      offset = start + size + (size & 1);
      if (offset > end) throw new Error("Missing WAVE chunk padding");
    }
    if (!format || !data) throw new Error("Missing WAVE format or data");
    const { codec, channels, rate, align, bits } = format;
    if (codec !== 1 || ![8, 16, 24, 32].includes(bits))
      throw new Error("Unsupported WAVE encoding");
    const width = bits / 8;
    if (!channels || channels > 8 || rate < 8000 || rate > 192000 ||
        align !== channels * width || !data.size || data.size % align)
      throw new Error("Invalid PCM layout");
    const frames = data.size / align;
    const buffer = this.context.createBuffer(channels, frames, rate);
    for (let c = 0; c < channels; c++) {
      const out = buffer.getChannelData(c);
      for (let i = 0; i < frames; i++) {
        const p = data.start + i * align + c * width;
        if (bits === 8) out[i] = (view.getUint8(p) - 128) / 128;
        else if (bits === 16) out[i] = view.getInt16(p, true) / 32768;
        else if (bits === 24) {
          const raw = view.getUint8(p) | view.getUint8(p + 1) << 8 | view.getUint8(p + 2) << 16;
          out[i] = ((raw << 8) >> 8) / 8388608;
        } else out[i] = view.getInt32(p, true) / 2147483648;
      }
    }
    return buffer;
  }

  volume(category, value) {
    const gain = category === "master" ? this.master : this.buses.get(category);
    if (!gain || !Number.isFinite(value)) throw new RangeError("Invalid volume");
    gain.gain.value = Math.max(0, Math.min(1, value));
  }

  zone(impulse, amount = 0) {
    if (!Number.isFinite(amount)) throw new RangeError("Invalid reverb amount");
    this.reverb.buffer = impulse;
    this.wet.gain.value = impulse ? Math.max(0, Math.min(1, amount)) : 0;
  }

  listener(position, forward, up) {
    const listener = this.context.listener;
    const time = this.context.currentTime;
    if (listener.positionX) {
      for (const [prefix, vector] of [["position", position], ["forward", forward], ["up", up]]) {
        for (let i = 0; i < 3; i++) listener[prefix + "XYZ"[i]].setValueAtTime(vector[i], time);
      }
    } else {
      listener.setPosition(...position);
      listener.setOrientation(...forward, ...up);
    }
  }

  play(buffer, { category = "sfx", position = null, loop = false } = {}) {
    const bus = this.buses.get(category);
    if (!bus) throw new RangeError("Unknown audio category");
    const source = this.context.createBufferSource();
    source.buffer = buffer;
    source.loop = loop;
    let output = source;
    let panner = null;
    if (position) {
      panner = this.context.createPanner();
      panner.panningModel = "HRTF";
      if (panner.positionX) {
        for (let i = 0; i < 3; i++) panner["position" + "XYZ"[i]].value = position[i];
      } else panner.setPosition(...position);
      source.connect(panner);
      output = panner;
    }
    output.connect(bus);
    source.onended = () => { source.disconnect(); if (panner) panner.disconnect(); };
    source.start();
    return source;
  }
}

// The browser requires a gesture before audio can start. Keep creation lazy.
export function installAudioHost(target = window) {
  let mixer = null;
  let resumeOnVisible = false;
  const visibility = () => {
    if (!mixer) return;
    const context = mixer.context;
    if (target.document.hidden) {
      resumeOnVisible = context.state === "running";
      if (resumeOnVisible) void context.suspend().catch(() => {});
    } else if (resumeOnVisible) {
      resumeOnVisible = false;
      void context.resume().catch(() => {});
    }
  };
  const activate = () => {
    if (target.document?.hidden) return;
    const AudioContextClass = target.AudioContext || target.webkitAudioContext;
    if (!AudioContextClass) return;
    try {
      if (!mixer) mixer = new AudioMixer(new AudioContextClass());
      void mixer.resume().catch(() => {});
    } catch (error) {
      console.warn("Audio initialization failed", error);
    }
  };
  target.addEventListener("pointerdown", activate);
  target.addEventListener("keydown", activate);
  target.document?.addEventListener("visibilitychange", visibility);
  const host = {
    get mixer() { return mixer; },
    updateListener(position, forward, up) {
      if (mixer) mixer.listener(position, forward, up);
    },
    playEncoded(bytes, options) {
      if (!mixer) return Promise.reject(new Error("Audio requires a user gesture first"));
      return mixer.playEncoded(bytes, options);
    },
    dispose() {
      target.removeEventListener("pointerdown", activate);
      target.removeEventListener("keydown", activate);
      target.document?.removeEventListener("visibilitychange", visibility);
      if (mixer) void mixer.context.close();
      mixer = null;
    },
  };
  return host;
}
