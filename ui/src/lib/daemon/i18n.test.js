import { test } from 'node:test';
import assert from 'node:assert/strict';

// The i18n module reads the language of the app: give it a minimal browser
globalThis.localStorage ??= { getItem: () => null, setItem() {}, removeItem() {} };

const { LOADERS } = await import('./i18n.svelte.js');
const ALL = { en: (await import('./locales/en.js')).default };
for (const [lang, load] of Object.entries(LOADERS)) ALL[lang] = (await load()).default;

test('every language has every key of the English dictionary', () => {
  const english = Object.keys(ALL.en);
  for (const lang of Object.keys(ALL)) {
    const missing = english.filter(key => !(key in ALL[lang]));
    assert.deepEqual(missing, [], `missing in ${lang}`);
  }
});

test('the translations keep the same {placeholders} as the English text', () => {
  const holes = text => [...String(text).matchAll(/\{(\w+)\}/g)].map(m => m[1]).sort();
  for (const lang of Object.keys(ALL)) {
    for (const [key, text] of Object.entries(ALL[lang])) {
      if (key in ALL.en && key.startsWith('help_')) continue; // {time} is an example there
      assert.deepEqual(holes(text), holes(ALL.en[key] ?? text), `${lang}.${key}`);
    }
  }
});
