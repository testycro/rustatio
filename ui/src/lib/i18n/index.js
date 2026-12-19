// UI translations. The English text of the interface is the key: `t('Refresh')` gives
// "Refresh" in English and the entry of the same name in the dictionary of the other
// languages (src/lib/i18n/locales). A missing entry falls back to the English text, so a new
// string never shows an empty label.
//
// Parameters: `t('Fix {count} torrent(s)', { count })` replaces `{count}`.
//
// The language is chosen once at startup (stored choice, else the language of the browser or
// the system, else English). Changing it reloads the page, so nothing has to be reactive.

import fr from './locales/fr.js';
import es from './locales/es.js';
import de from './locales/de.js';
import ru from './locales/ru.js';

// Same key as the daemon view (it shares the choice).
export const LANGUAGE_STORAGE_KEY = 'rustatio_lang';

export const LANGUAGES = Object.freeze([
  { code: 'en', name: 'English', locale: 'en-US' },
  { code: 'fr', name: 'Français', locale: 'fr-FR' },
  { code: 'es', name: 'Español', locale: 'es-ES' },
  { code: 'de', name: 'Deutsch', locale: 'de-DE' },
  { code: 'ru', name: 'Русский', locale: 'ru-RU' },
]);

export const DICTIONARIES = Object.freeze({ fr, es, de, ru });

const CODES = new Set(LANGUAGES.map(language => language.code));

/** Language code ("fr") from a browser tag ("fr-CA"), or null when it is not supported. */
export function matchLanguage(tag) {
  const code = String(tag || '')
    .toLowerCase()
    .split(/[-_]/)[0];
  return CODES.has(code) ? code : null;
}

/** First supported language of a list of browser tags, English when none matches. */
export function detectLanguage(tags = []) {
  for (const tag of tags) {
    const code = matchLanguage(tag);
    if (code) return code;
  }
  return 'en';
}

function readStored() {
  try {
    return matchLanguage(localStorage.getItem(LANGUAGE_STORAGE_KEY));
  } catch {
    return null;
  }
}

function browserTags() {
  if (typeof navigator === 'undefined') return [];
  return navigator.languages?.length ? [...navigator.languages] : [navigator.language];
}

/** Replace the `{name}` placeholders; an unknown placeholder is left as it is. */
export function interpolate(text, params) {
  if (!params) return text;
  return text.replace(/\{(\w+)\}/g, (match, name) =>
    Object.prototype.hasOwnProperty.call(params, name) ? String(params[name]) : match
  );
}

let current = readStored() ?? detectLanguage(browserTags());

if (typeof document !== 'undefined') document.documentElement.lang = current;

/** Translate an interface text (the English text is the key). */
export function t(key, params) {
  const table = DICTIONARIES[current];
  const text = table && Object.prototype.hasOwnProperty.call(table, key) ? table[key] : key;
  return interpolate(text, params);
}

const PLURAL_INDEX = {
  // index of the form to use, by the Intl plural category
  ru: { one: 0, few: 1, many: 2, other: 2 },
};

/**
 * Translate a text that depends on a number. The key holds the English forms, singular first:
 * `tn('{count} file|{count} files', count)`. The dictionary entry holds the forms of the
 * language in the same way (English, French, Spanish, German: 2 forms; Russian: 3 forms).
 * `{count}` is always available as a parameter.
 */
export function tn(key, count, params) {
  const table = DICTIONARIES[current];
  const entry = table && Object.prototype.hasOwnProperty.call(table, key) ? table[key] : key;
  const forms = entry.split('|');
  let index;
  if (forms.length === 1) index = 0;
  else {
    const category = new Intl.PluralRules(getLocale()).select(count);
    index = PLURAL_INDEX[current]?.[category] ?? (category === 'one' ? 0 : 1);
  }
  return interpolate(forms[Math.min(index, forms.length - 1)], { count, ...params });
}

/** Language in use ("en", "fr", ...). */
export function getLanguage() {
  return current;
}

/** BCP 47 tag to give to Intl and toLocaleString ("fr-FR"). */
export function getLocale() {
  return LANGUAGES.find(language => language.code === current)?.locale ?? 'en-US';
}

/** The stored choice: a language code, or 'auto' to follow the browser. */
export function getLanguagePreference() {
  return readStored() ?? 'auto';
}

/** Store the choice ('auto' forgets it) and reload so the whole interface follows. */
export function setLanguage(choice) {
  try {
    if (choice === 'auto' || !CODES.has(choice)) localStorage.removeItem(LANGUAGE_STORAGE_KEY);
    else localStorage.setItem(LANGUAGE_STORAGE_KEY, choice);
  } catch {
    // storage unavailable: the choice only lasts until the next start
  }
  if (typeof window !== 'undefined') window.location.reload();
}
