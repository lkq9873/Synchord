export function playAttentionSound(kind: "approval" | "error"): void {
  const AudioContextCtor = globalThis.AudioContext;
  if (!AudioContextCtor) return;
  const context = new AudioContextCtor();
  const oscillator = context.createOscillator();
  const gain = context.createGain();
  oscillator.type = "sine";
  oscillator.frequency.value = kind === "approval" ? 660 : 320;
  gain.gain.value = 0.04;
  oscillator.connect(gain);
  gain.connect(context.destination);
  oscillator.start();
  gain.gain.exponentialRampToValueAtTime(0.0001, context.currentTime + 0.18);
  oscillator.stop(context.currentTime + 0.2);
  oscillator.onended = () => void context.close();
}
