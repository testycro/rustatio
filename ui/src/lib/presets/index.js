import { normalizePreset } from '$lib/presets/customPreset.js';
import { t } from '../i18n/index.js';

// The texts of the built-in presets are translated here (they are keys of the dictionaries).
function translatePreset(preset) {
  return {
    ...preset,
    name: t(preset.name),
    description: t(preset.description),
    tips: (preset.tips ?? []).map(tip => t(tip)),
  };
}

// Auto-import all preset JSON files from this folder
// To add a new preset, just create a new .json file here - no code changes needed!

// Vite glob import - automatically finds all .json files
const presetModules = import.meta.glob('./*.json', { eager: true });

// Convert to array and sort (recommended first, then alphabetically)
export const builtInPresets = Object.values(presetModules)
  .map(module => module.default)
  .map(normalizePreset)
  .map(translatePreset)
  .sort((a, b) => {
    // Recommended presets first
    if (a.recommended && !b.recommended) return -1;
    if (!a.recommended && b.recommended) return 1;
    // Then sort alphabetically by name
    return a.name.localeCompare(b.name);
  });

export default builtInPresets;
