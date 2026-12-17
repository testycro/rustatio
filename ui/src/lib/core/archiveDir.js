import { get } from 'svelte/store';
import { getRunMode } from '$lib/api.js';
import { archiveSettings, isArchiveIncomplete, resolveArchiveDir } from './archiveSettings.js';

// Browser-only (WASM) mode has no torrent files on disk, so there is nothing to archive.
export function archiveSupported() {
  return getRunMode() !== 'wasm';
}

// Archive folder to send to the backend for the next deletion, or null.
export function currentArchiveDir() {
  return resolveArchiveDir(get(archiveSettings), archiveSupported());
}

// True when the archive checkbox is checked but no folder is filled in.
export function archiveIncomplete(settings) {
  return isArchiveIncomplete(settings, archiveSupported());
}
