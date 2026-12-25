import {
  Braces,
  CirclePlay,
  Funnel,
  ListChecks,
  ListFilter,
  Pause,
  Pencil,
  Play,
  Square,
  Tag,
  Tags,
  Trash2,
  Zap,
} from '@lucide/svelte';

const ACTION_ICONS = {
  start: Play,
  stop: Square,
  pause: Pause,
  resume: CirclePlay,
  delete: Trash2,
  update: Pencil,
  addtags: Tag,
  removetags: Tags,
};

const KIND_ICONS = {
  start: Zap,
  cond: Funnel,
  and: ListChecks,
  or: ListFilter,
  expr: Braces,
};

/** Icon of a block (or of a palette entry, which has the same shape). */
export function blockIcon(data) {
  return data.kind === 'action' ? (ACTION_ICONS[data.action] ?? Zap) : KIND_ICONS[data.kind];
}

/** Class that gives a block, its palette entry, its link and its minimap mark the same color. */
export function toneClass(data) {
  return data.kind === 'action' ? `dm-act-${data.action}` : `wf-tone-${data.kind}`;
}
