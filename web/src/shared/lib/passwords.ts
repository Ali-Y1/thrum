// What the board asks of a new password. The length is all a form can check: the
// board also refuses common, repeated and breached passwords, and says so in `details`.

export const passwordMinChars = 15;
export const passwordMaxChars = 256;

/** The rule, for the helper line under a new password. */
export const passwordRule = `At least ${passwordMinChars} characters. A long phrase works well; no other rules apply.`;

/** Counts as the board does: NFC-normalized Unicode code points. */
export const passwordChars = (password: string): number => [...password.normalize('NFC')].length;

/** Why [password] cannot be set, or null when its length is fine. */
export function passwordProblem(password: string): string | null {
  const chars = passwordChars(password);
  if (chars < passwordMinChars) return `A password needs at least ${passwordMinChars} characters; this has ${chars}.`;
  if (chars > passwordMaxChars) return `A password can have at most ${passwordMaxChars} characters.`;
  return null;
}
