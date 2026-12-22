// Small translation helper for the daemon view. The language is the one of the app (see
// lib/i18n). English is always there (fallback); the other languages are downloaded only when
// they are the one in use.
import { getLanguage, loadDictionary } from '../i18n/index.js';
import en from './locales/en.js';

export const LOADERS = Object.freeze({
  fr: () => import('./locales/fr.js'),
  es: () => import('./locales/es.js'),
  de: () => import('./locales/de.js'),
  ru: () => import('./locales/ru.js'),
});

// The language is fixed for the session (changing it reloads the page).
export const daemonI18n = { lang: getLanguage() };

const dictionary = { ...en, ...(await loadDictionary(LOADERS, daemonI18n.lang)) };

export function t(key, vars) {
  let text = dictionary[key] ?? key;
  if (vars) {
    for (const [name, value] of Object.entries(vars)) text = text.replaceAll(`{${name}}`, value);
  }
  return text;
}
