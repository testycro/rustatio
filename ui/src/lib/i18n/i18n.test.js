import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, it } from 'node:test';
import {
  LANGUAGES,
  LOADERS,
  detectLanguage,
  interpolate,
  loadDictionary,
  matchLanguage,
} from './index.js';

const SRC = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const CALL = /\b(tn?)\(\s*('(?:[^'\\\n]|\\.)*'|"(?:[^"\\\n]|\\.)*"|`(?:[^`\\]|\\.)*`)/g;
const EXPECTED_FORMS = { fr: 2, es: 2, de: 2, ru: 3 };

function sourceFiles(dir, found = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!['wasm', 'i18n', 'daemon'].includes(entry.name)) sourceFiles(full, found);
    } else if (/\.(svelte|js)$/.test(entry.name) && !entry.name.endsWith('.test.js')) {
      found.push(full);
    }
  }
  return found;
}

// Every t('…') / tn('…') key written in the sources: key -> is a plural.
function usedKeys() {
  const keys = new Map();
  for (const file of sourceFiles(SRC)) {
    const text = fs.readFileSync(file, 'utf8');
    for (const match of text.matchAll(CALL)) {
      let key;
      try {
        key = new Function(`return ${match[2]}`)();
      } catch {
        continue;
      }
      keys.set(key, match[1] === 'tn' || keys.get(key) === true);
    }
  }
  // Built-in presets: their name, description and tips are translated at load time.
  const presetDir = path.join(SRC, 'lib/presets');
  for (const file of fs.readdirSync(presetDir).filter(name => name.endsWith('.json'))) {
    const preset = JSON.parse(fs.readFileSync(path.join(presetDir, file), 'utf8'));
    for (const text of [preset.name, preset.description, ...(preset.tips ?? [])]) {
      if (text) keys.set(text, false);
    }
  }
  return keys;
}

const placeholders = text =>
  [...text.matchAll(/\{(\w+)\}/g)]
    .map(match => match[1])
    .sort()
    .join(',');
const forms = text => text.split('|');

const dictionaries = await Promise.all(
  Object.entries(LOADERS).map(async ([code, load]) => [code, (await load()).default])
);

describe('i18n dictionaries', () => {
  const keys = usedKeys();

  it('finds the texts of the interface', () => {
    assert.ok(keys.size > 500);
  });

  for (const [code, dictionary] of dictionaries) {
    describe(code, () => {
      it('translates every text used by the interface', () => {
        const missing = [...keys.keys()].filter(key => !(key in dictionary));
        assert.deepEqual(missing, []);
      });

      it('has no unused entry', () => {
        const unused = Object.keys(dictionary).filter(key => !keys.has(key));
        assert.deepEqual(unused, []);
      });

      it('keeps the placeholders of the source text', () => {
        const wrong = Object.entries(dictionary).filter(
          ([key, value]) =>
            placeholders(forms(key).join(' ')) !== placeholders(forms(value).join(' ')) &&
            // plural entries repeat {count} in each form: compare as sets
            [...new Set(placeholders(key).split(','))].join() !==
              [...new Set(placeholders(value).split(','))].join()
        );
        assert.deepEqual(
          wrong.map(([key]) => key),
          []
        );
      });

      it('gives the right number of forms to plural texts', () => {
        const wrong = [];
        for (const [key, isPlural] of keys) {
          if (!isPlural) continue;
          if (forms(dictionary[key]).length !== EXPECTED_FORMS[code]) wrong.push(key);
        }
        assert.deepEqual(wrong, []);
      });

      it('has no plural form in a plain text', () => {
        const wrong = Object.entries(dictionary).filter(
          ([key, value]) => !keys.get(key) && value.includes('|')
        );
        assert.deepEqual(
          wrong.map(([key]) => key),
          []
        );
      });
    });
  }
});

describe('language helpers', () => {
  it('lists the supported languages', () => {
    assert.deepEqual(
      LANGUAGES.map(language => language.code),
      ['en', 'fr', 'es', 'de', 'ru']
    );
  });

  it('matches browser language tags', () => {
    assert.equal(matchLanguage('fr-CA'), 'fr');
    assert.equal(matchLanguage('DE_at'), 'de');
    assert.equal(matchLanguage('ja'), null);
    assert.equal(matchLanguage(null), null);
  });

  it('picks the first supported language of the browser list', () => {
    assert.equal(detectLanguage(['ja-JP', 'es-MX', 'fr']), 'es');
    assert.equal(detectLanguage(['ja']), 'en');
    assert.equal(detectLanguage([]), 'en');
  });

  it('has a dictionary for every language but English', () => {
    assert.deepEqual(
      ['en', ...Object.keys(LOADERS)],
      LANGUAGES.map(language => language.code)
    );
  });

  it('falls back to English when a dictionary cannot be loaded', async t => {
    t.mock.method(console, 'warn', () => {});
    const loaders = {
      fr: () => Promise.resolve({ default: { a: 'b' } }),
      de: () => Promise.reject(new Error('gone')),
    };
    assert.deepEqual(await loadDictionary(loaders, 'fr'), { a: 'b' });
    assert.equal(await loadDictionary(loaders, 'de'), null);
    assert.equal(await loadDictionary(loaders, 'en'), null);
  });

  it('fills the placeholders and leaves unknown ones alone', () => {
    assert.equal(interpolate('{a} and {b}', { a: 1 }), '1 and {b}');
    assert.equal(interpolate('no params'), 'no params');
  });
});
