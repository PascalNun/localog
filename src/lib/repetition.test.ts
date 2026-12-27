import { describe, expect, it } from 'vitest';
import { isHeavilyRepeated, repeatedShare } from './repetition';

const segment = (text: string) => ({ text });

describe('repeatedShare', () => {
  it('counts only back-to-back repeats, not ones other speech separates', () => {
    const segments = [segment('yes'), segment('a long answer'), segment('yes')];
    expect(repeatedShare(segments)).toBe(0);
  });

  it('measures exactly what a run of repeats covers', () => {
    const segments = [segment('aaa'), segment('aaa'), segment('bbb')];
    expect(repeatedShare(segments)).toBeCloseTo(1 / 3);
  });

  it('trims surrounding whitespace before comparing', () => {
    const segments = [segment('same line'), segment('  same line  '), segment('  same line ')];
    expect(repeatedShare(segments)).toBeCloseTo(2 / 3);
  });

  it('is zero for an empty transcript and for empty segments', () => {
    expect(repeatedShare([])).toBe(0);
    expect(repeatedShare([segment(''), segment('')])).toBe(0);
  });

  it('recognises the measured loop shape: one line repeated hundreds of times', () => {
    const loop = 'I would like to have a clear view of the ceiling and a quiet';
    const segments = [
      ...Array.from({ length: 240 }, (_, i) => segment(`a whole sentence of real speech ${i}`)),
      ...Array.from({ length: 306 }, () => segment(loop)),
    ];
    expect(repeatedShare(segments)).toBeGreaterThan(0.4);
    expect(isHeavilyRepeated(segments)).toBe(true);
  });

  it('ignores short affirmations people really repeat in conversation', () => {
    const segments = [
      ...Array.from({ length: 50 }, (_, i) => segment(`a whole sentence of real speech ${i}`)),
      ...Array.from({ length: 10 }, () => segment('yes')),
    ];
    expect(isHeavilyRepeated(segments)).toBe(false);
  });
});

describe('isHeavilyRepeated', () => {
  it('warns at the threshold and not below it', () => {
    // 20 repeated characters of 100 total: exactly the threshold.
    const at = [segment('x'.repeat(60)), segment('y'.repeat(20)), segment('y'.repeat(20))];
    expect(repeatedShare(at)).toBeCloseTo(0.2);
    expect(isHeavilyRepeated(at)).toBe(true);
    // One character more of unique speech puts the same run below it.
    const below = [segment('x'.repeat(61)), segment('y'.repeat(20)), segment('y'.repeat(20))];
    expect(isHeavilyRepeated(below)).toBe(false);
  });

  it('is false for an empty transcript', () => {
    expect(isHeavilyRepeated([])).toBe(false);
  });
});
