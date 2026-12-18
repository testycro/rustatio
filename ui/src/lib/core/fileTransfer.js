import { getRunMode } from '$lib/api.js';

// Saves `data` as a JSON file the user chooses (desktop) or downloads (browser).
// Returns false when the user cancelled the save dialog.
export async function saveJsonFile(defaultFilename, data) {
  const json = JSON.stringify(data, null, 2);

  if (getRunMode() === 'desktop') {
    const { save } = await import('@tauri-apps/plugin-dialog');
    const path = await save({
      defaultPath: defaultFilename,
      filters: [{ name: 'JSON', extensions: ['json'] }],
    });
    if (!path) return false;

    const { invoke } = await import('@tauri-apps/api/core');
    await invoke('write_file', { path, contents: json });
    return true;
  }

  const url = URL.createObjectURL(new Blob([json], { type: 'application/json' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = defaultFilename;
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  URL.revokeObjectURL(url);
  return true;
}
