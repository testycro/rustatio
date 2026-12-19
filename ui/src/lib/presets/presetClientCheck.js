import { t } from '../i18n/index.js';
import { defaultClientDefinition, latestVersion } from '../clients/clientCatalog.js';

// Checks the client of a preset against the clients installed, before the preset is imported.

// null when the client of the preset is usable, otherwise what is wrong and what to use instead:
// - the client is not installed: the default client, at its latest version;
// - the preset pins a version the client no longer lists: the latest version of the same client.
export function inspectPresetClient(settings, definitions) {
  const clientId = settings?.selectedClient;
  if (!clientId || !Array.isArray(definitions) || definitions.length === 0) return null;

  const installed = definitions.find(definition => definition.id === clientId);
  if (!installed) {
    const fallback = defaultClientDefinition(definitions);
    return {
      kind: 'missing-client',
      clientId,
      version: settings.selectedClientVersion ?? null,
      fallbackClientId: fallback.id,
      fallbackClientName: fallback.name || fallback.id,
      fallbackVersion: latestVersion(fallback),
    };
  }

  const version = settings.selectedClientVersion;
  if (
    settings.useLatestClientVersion === false &&
    version &&
    !(installed.versions || []).includes(version)
  ) {
    return {
      kind: 'missing-version',
      clientId,
      version,
      fallbackClientId: installed.id,
      fallbackClientName: installed.name || installed.id,
      fallbackVersion: latestVersion(installed),
    };
  }

  return null;
}

export function describePresetClientProblem(problem) {
  const replacement = `${problem.fallbackClientName}${problem.fallbackVersion ? ` ${problem.fallbackVersion}` : ''}`;

  if (problem.kind === 'missing-version') {
    return t(
      'This preset uses {clientId} {version}, a version that is not in your list of clients. Import it with {replacement} instead?',
      { clientId: problem.clientId, version: problem.version, replacement }
    );
  }

  const used = `${problem.clientId}${problem.version ? ` ${problem.version}` : ''}`;
  return t(
    'This preset uses the client "{used}", which is not installed. Import it with the default client ({replacement}) instead?',
    { used, replacement }
  );
}

// The settings of the preset with the replacement client.
export function applyPresetClientFallback(settings, problem) {
  return {
    ...settings,
    selectedClient: problem.fallbackClientId,
    selectedClientVersion: problem.fallbackVersion,
    // A version of another client means nothing: follow the latest one
    ...(problem.kind === 'missing-client' ? { useLatestClientVersion: true } : {}),
  };
}
