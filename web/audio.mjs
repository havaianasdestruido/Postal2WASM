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
  }

  async resume() {
    if (this.context.state === "suspended") await this.context.resume();
  }

  async decode(bytes) {
    return this.context.decodeAudioData(bytes.slice(0));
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
    if (position) output.connect(this.reverb);
    source.onended = () => { source.disconnect(); if (panner) panner.disconnect(); };
    source.start();
    return source;
  }
}
