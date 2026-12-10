import { secondsAt } from '@/lib/format';
import type { RoughCutRun } from '@/lib/types';
import { t } from '@/lib/i18n';

/** Locked delivery conditions, their pre-check and the audition players. */
export function DeliveryPanel({
  run,
  confirm,
  confirmed,
  onConfirmedChange,
}: {
  run: RoughCutRun | null;
  confirm: boolean;
  confirmed: boolean;
  onConfirmedChange: (checked: boolean) => void;
}) {
  const hidden = !run || run.status === 'awaiting_proposal';
  const delivery = run?.delivery;
  const check = run?.delivery_check;
  const at = (frame: number) => (run ? secondsAt(frame, run.frame_rate) : '');

  return (
    <section
      id="deliveryPanel"
      hidden={hidden}
      aria-label={t('交付条件')}
      className="cut-summary grid gap-2 rounded-lg bg-accent-soft px-3 py-2 text-[13px] break-words"
    >
      {!hidden && run && (!delivery || !check) && (
        <p className="text-xs text-fg-2">{t('方案未包含精确片长、片尾或原声条件。需要时可在新方案中锁定。')}</p>
      )}
      {!hidden && run && delivery && check && (
        <>
          <strong className="font-semibold">{t('交付条件 · 方案预检通过')}</strong>
          {delivery.duration_ms && (
            <p>
              精确片长 {delivery.duration_ms / 1000} 秒 · {run.duration_frames} 帧
            </p>
          )}
          {delivery.end_title && (
            <p>
              片尾「{delivery.end_title.text}」至少 {delivery.end_title.min_ms / 1000} 秒 · 方案连续显示{' '}
              {at(check.end_title_frames)} 至最后一帧
            </p>
          )}
          {delivery.keep_voice.map((line, index) => {
            const start = check.voice_starts[index];
            const end = start + line.out_frame - line.in_frame;
            const gains = (run.voice ?? [])
              .filter(cue => cue.start_frame < end && cue.start_frame + cue.out_frame - cue.in_frame > start)
              .map(cue => cue.gain_db);
            const lowest = Math.min(0, ...gains);
            return (
              <div key={`${line.quote}-${index}`} className="cut-track border-l-2 border-l-accent pl-3">
                <strong className="font-medium">保留原话「{line.quote}」</strong>
                <p className="mt-1 text-xs text-fg-2">
                  {run.sources[line.source - 1]?.name ?? `${t('素材 ')}${line.source}`} · 第 {line.in_frame}–{line.out_frame - 1} 帧 · 成片{' '}
                  {at(start)} 起
                </p>
                <audio
                  controls
                  preload="none"
                  src={`/api/rough-cuts/${run.run_id}/audition/${index}`}
                  aria-label={`${t('试听原声「')}${line.quote}」`}
                  className="mt-1 w-full"
                />
                {lowest < 0 && (
                  <p className="mt-1 text-xs text-warn">
                    此处播放素材原声。方案最多降低 {-lowest} dB，导出后请试听成片混音。
                  </p>
                )}
              </div>
            );
          })}
          <p className="text-xs text-fg-2">
            {t('导出时复核工程与成片帧数。文字可读性、台词边界和混音清晰度仍需人工判断。')}
          </p>
          {confirm && (
            <label className="flex items-center gap-2 text-[13px]">
              <input
                id="confirmDelivery"
                type="checkbox"
                checked={confirmed}
                onChange={event => onConfirmedChange(event.target.checked)}
              />
              {delivery.keep_voice.length ? t('已试听每段原声，并确认台词完整、交付条件无遗漏') : t('已核对交付条件，无遗漏')}
            </label>
          )}
        </>
      )}
    </section>
  );
}
