/** Text for a crash screen. Translating can be what crashed, so this must not
 *  throw. */
export function crashText(translate: () => string, english: string): string {
  try {
    return translate();
  } catch {
    return english;
  }
}
