import type { RecipeWarning } from '@forgeshelf/client';

type Translate = (key: string, named: Record<string, unknown>, plural: number) => string;

/** A recipe warning in the user's language. */
export function warningText(warning: RecipeWarning, t: Translate, locale: string): string {
  if (warning.code === 'distributionPackage') {
    return t('recipe.warning.distributionPackage', { name: warning.name }, 1);
  }
  if (warning.code === 'checksNotBoundToTag') {
    return t('recipe.warning.checksNotBoundToTag', {}, 1);
  }
  const { name, sources, hidden } = warning;
  if (sources.length === 0) {
    return t('recipe.warning.hiddenSources', { name, n: hidden }, hidden);
  }
  if (hidden === 0) {
    const list = new Intl.ListFormat(locale, { type: 'conjunction' }).format(sources);
    return t('recipe.warning.otherSources', { name, sources: list }, sources.length);
  }
  return t('recipe.warning.otherAndHiddenSources', { name, sources: sources.join(', '), n: hidden }, hidden);
}
