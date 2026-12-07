/**
 * AudioWorklet do Postal2WASM (Fase 07).
 *
 * Carregado pelo runtime via `audioWorklet.addModule(url)` — o Rust descobre a
 * URL pelo `<meta name="p2-audio-worklet">` do `index.html`, entao este arquivo
 * **nao** pode usar `import` de caminhos relativos (o modulo e servido com nome
 * com hash e o servidor nao garante resolucao).
 *
 * Processador `p2-limiter`:
 *  - limitador de pico com ataque instantaneo e release exponencial (evita o
 *    clipping quando 32 vozes tocam juntas, como o `MaxChannels` do UE2);
 *  - ganho de compensacao para manter o RMS estavel quando o limitador atua;
 *  - publica `pico`/`rms`/`reducao` em `globalThis.__POSTAL2_AUDIO__` (o smoke
 *    test do CI le esses numeros — ver `webgpu-smoke.yml`).
 */
class Postal2Limiter extends AudioWorkletProcessor {
  constructor() {
    super();
    /** Envelope do pico absoluto (0..1). */
    this.envelope = 0;
    /** Fator de ganho atual do limitador (<= 1). */
    this.gain = 1;
    /** Tempo decorrido (s) desde o ultimo report. */
    this.reportElapsed = 0;
    this.peakMax = 0;
    this.sumSquares = 0;
    this.frames = 0;
    this.port.onmessage = (event) => {
      const data = event.data || {};
      if (data.type === "reset") {
        this.envelope = 0;
        this.gain = 1;
        this.reportElapsed = 0;
        this.peakMax = 0;
        this.sumSquares = 0;
        this.frames = 0;
      }
    };
  }

  process(inputs, outputs) {
    const input = inputs[0];
    const output = outputs[0];
    // Sem entrada: silencio nos canais de saida e o no continua vivo.
    if (!input || input.length === 0) {
      for (let ch = 0; ch < output.length; ch++) {
        output[ch].fill(0);
      }
      return true;
    }

    const frames = output[0].length;
    // Ataque rapido (1 ms) e release suave (~120 ms) para nao "bombear".
    const attack = Math.exp(-1 / (sampleRate * 0.001));
    const release = Math.exp(-1 / (sampleRate * 0.12));
    const ceiling = 0.95;

    for (let i = 0; i < frames; i++) {
      // Pico do frame entre todos os canais de entrada.
      let peak = 0;
      for (let ch = 0; ch < input.length; ch++) {
        const src = input[ch];
        if (i < src.length) {
          const v = Math.abs(src[i]);
          if (v > peak) peak = v;
        }
      }
      // Envelope: sobe instantaneo, desce com release.
      this.envelope = peak > this.envelope ? peak : this.envelope * release + peak * (1 - release);
      const target = this.envelope > ceiling ? ceiling / this.envelope : 1;
      // Ganho: reduz na hora (attack curto) e recupera devagar.
      if (target < this.gain) {
        this.gain = target + (this.gain - target) * attack;
      } else {
        this.gain = target + (this.gain - target) * release;
      }
      for (let ch = 0; ch < output.length; ch++) {
        const src = input[ch] || input[0];
        const dry = i < src.length ? src[i] : 0;
        const out = dry * this.gain;
        output[ch][i] = out > ceiling ? ceiling : out < -ceiling ? -ceiling : out;
      }
      if (peak > this.peakMax) this.peakMax = peak;
      this.sumSquares += peak * peak;
    }
    this.frames += frames;

    // Report a cada ~100 ms (sem custo perceptivel por frame de audio).
    this.reportElapsed += frames / sampleRate;
    if (this.reportElapsed >= 0.1) {
      const rms = this.frames > 0 ? Math.sqrt(this.sumSquares / this.frames) : 0;
      this.port.postMessage({
        type: "stats",
        peak: this.peakMax,
        rms,
        reduction: Math.max(0, 1 - this.gain),
        frames: this.frames,
      });
      const status = globalThis.__POSTAL2_AUDIO__ || (globalThis.__POSTAL2_AUDIO__ = {});
      status.peak = this.peakMax;
      status.rms = rms;
      status.reduction = Math.max(0, 1 - this.gain);
      status.workletFrames = this.frames;
      this.reportElapsed = 0;
      this.peakMax = 0;
      this.sumSquares = 0;
      this.frames = 0;
    }
    // `true` mantem o processador vivo enquanto o contexto existir.
    return true;
  }
}

registerProcessor("p2-limiter", Postal2Limiter);
