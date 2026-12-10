import { useLayoutEffect, useRef, useState } from 'react';
import { t } from '@/lib/i18n';

type Pane = 'mediaBin' | 'assistantPanel' | 'projectInspector';

/** Width is constrained by CSS so a window resize always leaves room for playback. */
export function ColumnDivider({ pane }: { pane: Pane }) {
  const left = pane === 'mediaBin';
  const ref = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; width: number } | null>(null);
  const [width, setWidth] = useState(0);
  const variable = left ? '--bin-size' : '--side-size';
  const sign = left ? 1 : -1;

  useLayoutEffect(() => {
    const column = document.getElementById(pane);
    if (!column) return;
    const observer = new ResizeObserver(() => setWidth(column.offsetWidth));
    observer.observe(column);
    return () => observer.disconnect();
  }, [pane]);

  function resize(next: number | null) {
    const container = ref.current?.parentElement;
    if (!container) return;
    if (next === null) container.style.removeProperty(variable);
    else container.style.setProperty(variable, Math.round(next) + 'px');
  }

  return (
    <div ref={ref} className="column-divider" role="separator" tabIndex={0} data-edge={left ? 'left' : 'right'}
      aria-orientation="vertical" aria-controls={pane}
      aria-label={left ? t('调整素材库宽度') : t('调整右侧栏宽度')}
      aria-valuemin={left ? 244 : 352} aria-valuemax={left ? 500 : 620} aria-valuenow={width}
      title={t('拖动或按左右键调整，双击或按回车复位')}
      onPointerDown={event => {
        if (event.button !== 0 || !event.isPrimary) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        drag.current = { x: event.clientX, width };
      }}
      onPointerMove={event => {
        if (drag.current) resize(drag.current.width + sign * (event.clientX - drag.current.x));
      }}
      onLostPointerCapture={() => { drag.current = null; }}
      onDoubleClick={() => resize(null)}
      onKeyDown={event => {
        if (event.key === 'Enter') resize(null);
        else if (event.key === 'ArrowLeft') resize(width - sign * 20);
        else if (event.key === 'ArrowRight') resize(width + sign * 20);
        else return;
        event.preventDefault();
      }}
    />
  );
}
