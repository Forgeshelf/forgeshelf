/** Copy `text`; false when the browser refuses (no clipboard outside a
 *  secure context, or permission denied), so the caller can say so. */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}
