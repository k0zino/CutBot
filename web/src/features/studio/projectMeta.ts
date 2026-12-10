import { decimalSeconds } from '@/lib/format';
import { t } from '@/lib/i18n';
import type { Preset, Project } from '@/lib/types';

/** "clean-explainer · 6 秒 · EffectCraft 亮点" for the title bar. */
export function projectDetails(project: Project | null, presets: Preset[]): string {
  if (!project || project.status !== 'ready') return '';
  const preset = presets.find(item => item.id === project.preset_id);
  const motion = project.artifacts.some(artifact => artifact.role === 'cutecube_animation')
    ? t('CuteCube 亮点')
    : project.artifacts.some(artifact => artifact.role === 'effectcraft_highlight')
      ? t('EffectCraft 亮点')
      : null;
  return [preset?.name, `${decimalSeconds(BigInt(project.duration_ticks), 3)}${t(' 秒')}`, motion].filter(Boolean).join('  ·  ');
}
