import { t, tn } from '../i18n/index.js';
import {
  HTTP_VERSIONS,
  VERSION_SCHEMES,
  definitionFromForm,
  formFromDefinition,
  slugifyClientId,
  validateClientForm,
} from './clientDefinitions.js';

// Export / import of client definitions as a JSON file. Pure functions (unit tested).

export const CLIENTS_EXPORT_TYPE = 'rustatio-clients';
export const CLIENTS_EXPORT_VERSION = 1;
export const MAX_IMPORTED_CLIENTS = 100;
export const MAX_IMPORT_BYTES = 1024 * 1024;

function text(value) {
  return typeof value === 'string' ? value.trim() : '';
}

function flag(value, fallback) {
  return typeof value === 'boolean' ? value : fallback;
}

// The known fields of a definition, with the right types. Nothing else comes through: the file
// may come from anyone.
function cleanDefinition(raw) {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;

  const versions = [];
  for (const version of Array.isArray(raw.versions) ? raw.versions : []) {
    const value = text(version);
    if (value && !versions.includes(value)) versions.push(value);
  }

  return {
    id: text(raw.id),
    name: text(raw.name),
    default_version: text(raw.default_version),
    versions,
    default_port: raw.default_port ?? null,
    is_default: false,
    peer_id_code: text(raw.peer_id_code),
    user_agent: text(raw.user_agent),
    version_scheme: text(raw.version_scheme) || 'major_minor_patch',
    fallback_version_code: text(raw.fallback_version_code) || null,
    num_want: raw.num_want ?? 200,
    supports_compact: flag(raw.supports_compact, true),
    supports_crypto: flag(raw.supports_crypto, true),
    http_version: text(raw.http_version) || 'http11',
  };
}

// '' when the definition can be used, otherwise the first problem found.
function definitionProblem(clean) {
  if (!VERSION_SCHEMES.some(scheme => scheme.id === clean.version_scheme)) {
    return t('Unknown version code "{version_scheme}"', { version_scheme: clean.version_scheme });
  }
  if (!HTTP_VERSIONS.some(version => version.id === clean.http_version)) {
    return t('Unknown HTTP version "{http_version}"', { http_version: clean.http_version });
  }
  return validateClientForm(formFromDefinition(clean), { existingIds: [], isNew: true });
}

// Same shape for what is saved and what is in a file: used to tell identical clients apart.
function canonicalDefinition(definition) {
  const clean = cleanDefinition(definition);
  return clean ? { ...definitionFromForm(formFromDefinition(clean)), is_default: false } : null;
}

function sameDefinition(left, right) {
  return JSON.stringify(canonicalDefinition(left)) === JSON.stringify(canonicalDefinition(right));
}

// Same client apart from its id and its name.
function sameContent(left, right) {
  const strip = definition => ({ ...canonicalDefinition(definition), id: '', name: '' });
  return JSON.stringify(strip(left)) === JSON.stringify(strip(right));
}

// A client of this id that an earlier import already added under another id.
function earlierImport(originalId, definition, known) {
  const pattern = new RegExp(`^${originalId}-imported(-\\d+)?$`);
  return [...known.values()].some(
    candidate => pattern.test(candidate.id) && sameContent(candidate, definition)
  );
}

export function buildClientsExport(definitions, { now = new Date() } = {}) {
  return {
    version: CLIENTS_EXPORT_VERSION,
    type: CLIENTS_EXPORT_TYPE,
    exportedAt: typeof now?.toISOString === 'function' ? now.toISOString() : '',
    // The default flag belongs to the installation, not to the client
    clients: definitions.map(definition => {
      const { is_default: _isDefault, ...rest } = canonicalDefinition(definition) ?? {};
      return rest;
    }),
  };
}

export function clientsExportFilename(definitions) {
  if (definitions.length === 1) {
    return `rustatio-client-${slugifyClientId(definitions[0].id) || 'custom'}.json`;
  }
  return 'rustatio-clients.json';
}

function uniqueImportedId(id, taken) {
  let candidate = `${id}-imported`;
  for (let counter = 2; taken.has(candidate); counter += 1) {
    candidate = `${id}-imported-${counter}`;
  }
  return candidate;
}

function uniqueImportedName(name, takenNames) {
  let candidate = `${name} (imported)`;
  for (let counter = 2; takenNames.has(candidate.toLowerCase()); counter += 1) {
    candidate = `${name} (imported ${counter})`;
  }
  return candidate;
}

// Reads a clients file against the clients already installed. Never overwrites a client:
// - identical to an installed client: skipped;
// - same id but different: imported as a new client with another id and name;
// - invalid: reported and left out.
// The imported clients are never the default client.
export function parseClientsImport(content, existingDefinitions = []) {
  let data;
  try {
    data = JSON.parse(content);
  } catch {
    return { error: t('The file is not valid JSON.') };
  }

  if (data?.type !== CLIENTS_EXPORT_TYPE) {
    return { error: t('This is not a Rustatio++ clients file.') };
  }

  const list = Array.isArray(data.clients) ? data.clients : data.client ? [data.client] : [];
  if (list.length === 0) return { error: t('The file does not contain any client.') };
  if (list.length > MAX_IMPORTED_CLIENTS) {
    return {
      error: t('The file contains too many clients (maximum {MAX_IMPORTED_CLIENTS}).', {
        MAX_IMPORTED_CLIENTS,
      }),
    };
  }

  const known = new Map(existingDefinitions.map(definition => [definition.id, definition]));
  const taken = new Set(known.keys());
  const takenNames = new Set(existingDefinitions.map(item => String(item.name).toLowerCase()));
  const clients = [];
  const skipped = [];
  const invalid = [];

  list.forEach((raw, index) => {
    const clean = cleanDefinition(raw);
    const label = clean?.id || clean?.name || `#${index + 1}`;
    if (!clean) {
      invalid.push({ id: label, error: t('Not a client definition') });
      return;
    }

    const problem = definitionProblem(clean);
    if (problem) {
      invalid.push({ id: label, error: problem });
      return;
    }

    const definition = canonicalDefinition(clean);
    if (taken.has(definition.id)) {
      if (sameDefinition(known.get(definition.id), definition)) {
        skipped.push({ id: definition.id, reason: t('already installed') });
        return;
      }
      const originalId = definition.id;
      if (earlierImport(originalId, definition, known)) {
        skipped.push({ id: originalId, reason: t('already installed') });
        return;
      }
      definition.id = uniqueImportedId(originalId, taken);
      definition.name = uniqueImportedName(definition.name, takenNames);
      clients.push({ definition, originalId });
    } else {
      clients.push({ definition, originalId: null });
    }

    taken.add(definition.id);
    known.set(definition.id, definition);
    takenNames.add(definition.name.toLowerCase());
  });

  return { clients, skipped, invalid };
}

// Message shown after an import. `failures` are the clients the backend refused.
export function describeClientsImport(result, { imported = 0, failures = [] } = {}) {
  const parts = [];
  if (imported > 0) {
    const renamed = result.clients.filter(item => item.originalId).length;
    parts.push(
      tn('{count} client imported|{count} clients imported', imported) +
        (renamed > 0 ? t(' ({renamed} renamed because its ID was already used)', { renamed }) : '')
    );
  }
  if (result.skipped.length > 0)
    parts.push(t('{count} already installed', { count: result.skipped.length }));

  const problems = [...result.invalid.map(item => `${item.id}: ${item.error}`), ...failures];

  return {
    message: parts.join(', '),
    error: problems.length > 0 ? t('Not imported — {join}', { join: problems.join('; ') }) : '',
  };
}
