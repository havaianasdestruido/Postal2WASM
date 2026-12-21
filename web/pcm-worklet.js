// Streaming PCM output. The producer sends planar Float32Array channels.
class PcmStreamProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.queue = [];
    this.offset = 0;
    this.frames = 0;
    this.port.onmessage = ({ data }) => {
      if (data?.type === "clear") {
        this.queue = [];
        this.offset = this.frames = 0;
      } else if (data?.type === "pcm") {
        const channels = data.channels;
        if (!Array.isArray(channels) || !channels.length ||
            !channels.every(c => c instanceof Float32Array && c.length === channels[0].length) ||
            !channels[0].length || this.frames + channels[0].length > sampleRate * 2) return;
        this.queue.push(channels);
        this.frames += channels[0].length;
      }
    };
  }
  process(inputs, outputs) {
    const output = outputs[0];
    if (!output?.length) return true;
    for (let i = 0; i < output[0].length && this.queue.length; i++) {
      const channels = this.queue[0];
      for (let c = 0; c < output.length; c++) {
        output[c][i] = channels[Math.min(c, channels.length - 1)][this.offset];
      }
      this.offset++;
      this.frames--;
      if (this.offset === channels[0].length) {
        this.queue.shift();
        this.offset = 0;
      }
    }
    return true;
  }
}
registerProcessor("pcm-stream", PcmStreamProcessor);
