import { useEffect, useRef, useState } from 'react';
import { ArrowRight, FileVideo, Search } from '@/components/icons';
import { Modal } from '@/components/ui/Modal';
import type { MenuEntry } from '@/components/ui/Menu';
import { byLastEdit, openProject, projectDialogs, STARTS } from '@/features/projects/actions';
import { t } from '@/lib/i18n';
import { goTo } from '@/lib/router';
import { useApp, useLocked } from '@/store/app';

export const modifier = /Mac|iPhone|iPad/.test(navigator.platform) ? '⌘' : 'Ctrl';

interface Result {
  label: string;
  group: string;
  project?: boolean;
  run: () => void;
}

/** Uses the same availability checks and actions as the application menu. */
export function QuickOpen({ entries, close }: { entries: MenuEntry[]; close: () => void }) {
  const data = useApp(state => state.data);
  const locked = useLocked();
  const [value, setValue] = useState('');
  const [index, setIndex] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const commands: Result[] = [];
  const projects: Result[] = [];
  if (data && !locked) {
    for (const item of data.projects.slice().sort(byLastEdit)) {
      projects.push({ label: item.name, group: t('打开工程'), project: true, run: () => void openProject(item.id) });
    }
    for (const item of STARTS) {
      commands.push({ label: t(item.title), group: t('快速开始'), run: () => projectDialogs.emit({ kind: item.id }) });
    }
  }
  let group = '';
  for (const entry of entries) {
    if (entry.section) group = entry.section;
    if (!entry.disabled && !entry.danger && entry.onSelect && typeof entry.label === 'string') {
      commands.push({ label: entry.label, group, run: entry.onSelect });
    }
  }
  for (const [page, label] of [
    ['projects', t('我的工程')], ['subtitles', t('字幕审阅')], ['library', t('音频库')], ['prompts', t('剪辑技能')],
  ] as const) {
    commands.push({ label, group: t('页面'), run: () => goTo(page) });
  }
  const query = value.trim().toLowerCase();
  const results = query
    ? [...projects, ...commands].filter(item => (item.label + ' ' + item.group).toLowerCase().includes(query))
    : [...projects.slice(0, 4), ...commands];
  const current = Math.min(index, results.length - 1);

  useEffect(() => { input.current?.focus(); }, []);
  useEffect(() => {
    list.current?.children[current]?.scrollIntoView({ block: 'nearest' });
  }, [current, value]);

  function choose(item: Result) {
    close();
    item.run();
  }

  return (
    <Modal id="quickOpen" title={t('快速打开')} className="quick-open" bodyClassName="!p-0"
      open onOpenChange={close}>
      <div className="quick-query">
        <Search size={18} />
        <input role="combobox" ref={input} autoComplete="off" aria-expanded="true" aria-controls="quickResults"
          aria-activedescendant={current >= 0 ? 'quick-result-' + current : undefined}
          aria-label={t('搜索工程或命令')} placeholder={t('搜索工程或命令')} value={value}
          onChange={event => { setValue(event.target.value); setIndex(0); }}
          onKeyDown={event => {
            if (event.nativeEvent.isComposing || !results.length) return;
            if (event.key === 'Enter') {
              event.preventDefault();
              choose(results[current]);
            } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
              event.preventDefault();
              setIndex((current + (event.key === 'ArrowDown' ? 1 : -1) + results.length) % results.length);
            }
          }} />
        <kbd>Esc</kbd>
      </div>
      <div ref={list} id="quickResults" role="listbox" aria-label={t('快速打开')}>
        {results.map((item, n) => (
          <button type="button" role="option" id={'quick-result-' + n} key={n} tabIndex={-1}
            aria-selected={current === n} onMouseMove={() => setIndex(n)} onClick={() => choose(item)}>
            {item.project ? <FileVideo size={16} /> : <ArrowRight size={15} />}
            <span className="min-w-0 flex-1 truncate">{item.label}</span>
            <small>{item.group}</small>
          </button>
        ))}
      </div>
      {!results.length && <p className="p-6 text-center text-fg-3">{t('未找到工程或命令')}</p>}
    </Modal>
  );
}
