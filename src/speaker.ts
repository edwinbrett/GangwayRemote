/** Seconds between the arrival of a sound and playing it, so that the next one is in time. */
const AHEAD = 0.1;
/** Further behind than this, sound is dropped to catch up. */
const BEHIND = 0.5;
const IDLE = 10_000;

/** When to play a piece that takes `length` after the last one ended at `next`, or null to drop it. */
export function slot(now: number, next: number): number | null {
  // Nothing was playing, or it ran out.
  if (next <= now) return now + AHEAD;
  return next - now > BEHIND ? null : next;
}

/** Plays the sound of one remote desktop. Uses no sound device until there is something to play. */
export function startSpeaker() {
  let context: AudioContext | null = null;
  let next = 0;
  let idle = 0;
  const stop = () => {
    window.clearTimeout(idle);
    context?.close().catch(() => {});
    context = null;
  };
  return {
    stop,
    play: (rate: number, channels: number, samples: Int16Array) => {
      const length = Math.floor(samples.length / channels);
      if (!length) return;
      try {
        if (context?.sampleRate !== rate) {
          stop();
          // At the sound's own rate. Otherwise each piece is converted by itself, which clicks.
          context = new AudioContext({ sampleRate: rate });
          next = 0;
        }
        const at = slot(context!.currentTime, next);
        window.clearTimeout(idle);
        idle = window.setTimeout(stop, IDLE);
        if (at === null) return;
        const buffer = context!.createBuffer(channels, length, rate);
        for (let channel = 0; channel < channels; channel++) {
          const data = buffer.getChannelData(channel);
          for (let i = 0; i < length; i++) data[i] = samples[i * channels + channel] / 32768;
        }
        const source = context!.createBufferSource();
        source.buffer = buffer;
        source.connect(context!.destination);
        source.start(at);
        next = at + buffer.duration;
      } catch {
        // No sound device. The desktop works without.
        stop();
      }
    },
  };
}
