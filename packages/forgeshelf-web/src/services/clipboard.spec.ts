import { afterEach, describe, expect, it, vi } from 'vitest';

import { copyText } from '@/services/clipboard';

describe('copyText', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('reports success and failure', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('navigator', { clipboard: { writeText } });
    expect(await copyText('x')).toBe(true);
    expect(writeText).toHaveBeenCalledWith('x');

    writeText.mockRejectedValue(new Error('denied'));
    expect(await copyText('x')).toBe(false);
    // No clipboard at all (plain http).
    vi.stubGlobal('navigator', {});
    expect(await copyText('x')).toBe(false);
  });
});
