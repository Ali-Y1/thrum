import { describe, expect, it } from 'vitest';
import { passwordChars, passwordMaxChars, passwordMinChars, passwordProblem } from './passwords';

describe('a new password', () => {
  it('needs 15 characters', () => {
    expect(passwordMinChars).toBe(15);
    expect(passwordProblem('a'.repeat(14))).toBe('A password needs at least 15 characters; this has 14.');
    expect(passwordProblem('a'.repeat(15))).toBeNull();
  });

  it('has at most 256', () => {
    expect(passwordProblem('a'.repeat(passwordMaxChars))).toBeNull();
    expect(passwordProblem('a'.repeat(passwordMaxChars + 1))).toBe('A password can have at most 256 characters.');
  });

  it('counts as the board does: code points, after NFC', () => {
    // UTF-16 counts this emoji twice; the board counts it once.
    expect(passwordChars('😀'.repeat(15))).toBe(15);
    expect('😀'.repeat(14).length).toBe(28);
    expect(passwordProblem('😀'.repeat(14))).toBe('A password needs at least 15 characters; this has 14.');
    // e + a combining accent is one character once composed.
    expect(passwordChars('é')).toBe(1);
  });
});
