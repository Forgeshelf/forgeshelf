import { HttpError } from '@forgeshelf/client';
import { afterEach, describe, expect, it } from 'vitest';

import i18n from '@/plugins/i18n';
import { errorMessage } from '@/services/errors';

const t = i18n.global.t as (key: string, named?: Record<string, unknown>) => string;

describe('errorMessage', () => {
  afterEach(() => {
    i18n.global.locale.value = 'en';
  });

  it('translates known server messages, with their variable parts', () => {
    i18n.global.locale.value = 'fr';
    expect(errorMessage(new HttpError(409, 'this repository is already watched'), t)).toBe(
      'Ce dépôt est déjà surveillé.'
    );
    expect(errorMessage(new HttpError(400, 'keepReleases must be between 1 and 1000'), t)).toBe(
      'Releases gardées : entre 1 et 1000.'
    );
    expect(errorMessage(new HttpError(400, 'excludePattern is not a valid regex: unclosed group'), t)).toBe(
      "excludePattern n'est pas une expression régulière valide : unclosed group"
    );
    expect(errorMessage(new HttpError(409, 'the source was changed meanwhile, reload and retry'), t)).toBe(
      'Cette source a été modifiée entre-temps. Rechargez la page et modifiez-la à nouveau.'
    );
  });

  it('explains other errors by status, with the server words as detail', () => {
    i18n.global.locale.value = 'fr';
    expect(errorMessage(new HttpError(400, 'something new'), t)).toBe('La requête a été refusée. (something new)');
    expect(errorMessage(new HttpError(403, 'forbidden'), t)).toBe("Vous n'avez pas les droits pour cette action.");
    i18n.global.locale.value = 'en';
    expect(errorMessage(new HttpError(400, 'something new'), t)).toBe('something new');
    expect(errorMessage(new Error('network'), t)).toBe('Something went wrong, try again.');
  });
});
