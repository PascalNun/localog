/**
 * The share of a transcript's characters that sit in back-to-back repeats of the
 * previous segment — the shape a transcription loop takes when the audio was
 * mostly silence or noise. Measured on a real meeting: one sentence repeated 306
 * times covered 52% of its 38,000 characters. Short affirmations people really
 * repeat in conversation cover too few characters to matter, and repeats that
 * other speech separates are not counted at all.
 */
export function repeatedShare(segments: { text: string }[]): number {
  let total = 0;
  let repeated = 0;
  let previous: string | null = null;
  for (const segment of segments) {
    const text = segment.text.trim();
    total += text.length;
    if (previous !== null && text !== '' && text === previous) {
      repeated += text.length;
    }
    previous = text;
  }
  return total === 0 ? 0 : repeated / total;
}

/** The share at which a transcript repeats itself enough to be worth telling about. */
const HEAVY_REPETITION_SHARE = 0.2;

export function isHeavilyRepeated(segments: { text: string }[]): boolean {
  return repeatedShare(segments) >= HEAVY_REPETITION_SHARE;
}
