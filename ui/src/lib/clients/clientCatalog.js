// Client definitions currently saved (same list in every mode), kept here so that presets can be
// resolved synchronously when they are applied. Filled by the app at startup and by the clients
// manager after each change; while it is empty, presets are applied as written.

let catalog = [];

export function setClientCatalog(definitions) {
  catalog = Array.isArray(definitions) ? definitions.filter(definition => definition?.id) : [];
}

export function getClientCatalog() {
  return catalog;
}

function versionParts(version) {
  return (String(version ?? '').match(/\d+/g) || []).map(Number);
}

// Negative when `left` is older than `right`, positive when newer, 0 when equal.
export function compareVersions(left, right) {
  const a = versionParts(left);
  const b = versionParts(right);
  for (let index = 0; index < Math.max(a.length, b.length); index += 1) {
    const difference = (a[index] ?? 0) - (b[index] ?? 0);
    if (difference !== 0) return difference;
  }
  return 0;
}

// Newest version of a client definition, whatever the order of its list.
export function latestVersion(definition) {
  const versions = definition?.versions || [];
  if (versions.length === 0) return definition?.default_version || null;
  return versions.reduce((latest, version) =>
    compareVersions(version, latest) > 0 ? version : latest
  );
}

// Version selected when nothing else was chosen for a client: its "default version" when it is
// still listed, else the first of the list.
export function preferredVersion(clientId, versions, definitions = catalog) {
  const list = versions || [];
  const wanted = definitions.find(definition => definition.id === clientId)?.default_version;
  return wanted && list.includes(wanted) ? wanted : list[0];
}

// The client flagged as default, else the first one.
export function defaultClientDefinition(definitions = catalog) {
  return definitions.find(definition => definition.is_default) || definitions[0] || null;
}

// Port used when neither the preset nor the client gives one.
export const FALLBACK_PORT = 6881;

// Client, version and port a preset really uses:
// - client and version: the client chosen in the preset with its newest version (unless the
//   preset pins a version the client still lists, `useLatestClientVersion: false`); no client in
//   the preset (or one that no longer exists): the default client and its default version,
//   whatever the preset says about the version;
// - port: the port of the preset, else the port of that client, else 6881.
// The same rules are applied by the backend (rustatio-core, resolve_preset_client).
export function resolvePresetClient(settings = {}, definitions = catalog) {
  if (definitions.length === 0) {
    // Catalog not loaded (yet): a preset without version must not keep the version of the
    // client previously selected on the instance (e.g. a qBittorrent version announced as
    // Transmission). null lets the default version of the client be used.
    return settings.selectedClient && settings.selectedClientVersion === undefined
      ? { ...settings, selectedClientVersion: null }
      : settings;
  }

  const chosen = settings.selectedClient
    ? definitions.find(definition => definition.id === settings.selectedClient)
    : null;

  if (!chosen) {
    const definition = defaultClientDefinition(definitions);
    if (!definition) return settings;
    return {
      ...settings,
      selectedClient: definition.id,
      selectedClientVersion:
        preferredVersion(definition.id, definition.versions, definitions) ??
        definition.default_version ??
        null,
      port: settings.port ?? definition.default_port ?? FALLBACK_PORT,
    };
  }

  const keepVersion =
    settings.useLatestClientVersion === false &&
    settings.selectedClientVersion &&
    (chosen.versions || []).includes(settings.selectedClientVersion);

  return {
    ...settings,
    selectedClient: chosen.id,
    selectedClientVersion: keepVersion ? settings.selectedClientVersion : latestVersion(chosen),
    port: settings.port ?? chosen.default_port ?? FALLBACK_PORT,
  };
}
