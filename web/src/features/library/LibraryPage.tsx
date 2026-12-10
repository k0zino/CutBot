import { useEffect, useMemo, useRef, useState } from 'react';
import { Music, Search, Trash2, Upload, Volume2 } from '@/components/icons';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { PageHeader } from '@/components/PageHeader';
import { EmptyState, SearchField } from '@/components/ui/surfaces';
import { api } from '@/lib/api';
import { cn } from '@/lib/cn';
import type { LibraryItem } from '@/lib/types';
import { reloadAfterWrite, showWriteError, useApp, useLocked } from '@/store/app';
import { confirmAction } from '@/store/ui';
import { ImportDialog } from './ImportDialog';
import { t } from '@/lib/i18n';

const KINDS = [
  { value: 'all', label: '所有类型' },
  { value: 'music', label: '配乐' },
  { value: 'sfx', label: '音效' },
];

export function LibraryPage() {
  const library = useApp(state => state.data?.library);
  const locked = useLocked();
  const [query, setQuery] = useState('');
  const [kind, setKind] = useState('all');
  const [importOpen, setImportOpen] = useState(false);
  const listRef = useRef<HTMLElement>(null);

  const items = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return (library ?? []).filter(
      item =>
        (kind === 'all' || item.kind === kind) &&
        `${item.name} ${item.tags.join(' ')}`.toLowerCase().includes(needle),
    );
  }, [library, kind, query]);

  // Leaving the page must not leave a preview playing.
  useEffect(() => {
    const list = listRef.current;
    return () => {
      for (const audio of list?.querySelectorAll('audio') ?? []) audio.pause();
    };
  }, []);

  /** Only one preview at a time, exactly like a single monitor. */
  function pauseOthers(current: HTMLAudioElement) {
    for (const other of listRef.current?.querySelectorAll('audio') ?? []) {
      if (other !== current) other.pause();
    }
  }

  async function remove(item: LibraryItem) {
    const message = `${t('删除「')}${item.name}${t('」及其本机副本？正在被工程引用的文件不会被删除。')}`;
    if (!(await confirmAction(t('删除音频'), message, t('删除'), true))) return;
    await useApp.getState().work(async () => {
      const app = useApp.getState();
      app.notice('libraryStatus');
      try {
        await api<unknown>(`/api/library/${item.id}`, { method: 'DELETE' });
        await reloadAfterWrite(undefined, 'libraryStatus', t('已从共享音频库删除'));
      } catch (error) {
        await showWriteError('libraryStatus', error);
      }
    });
  }

  return (
    <section
      id="libraryPage"
      aria-label={t('音频库')}
      className="page-shell"
    >
      <PageHeader
        title={t('共享音频库')}
        description={t('文件存入共享音频库，可用作示例工程的配乐或音效。')}
        actions={
          <Button
            id="openImport"
            variant="primary"
            size="lg"
            icon={<Upload className="size-4" aria-hidden="true" />}
            disabled={locked || !library}
            onClick={() => setImportOpen(true)}
          >
            {t('导入音频')}
          </Button>
        }
      />

      <Notice slot="libraryStatus" />

      <div className="surface-toolbar" hidden={!library?.length}>
        <SearchField
          id="librarySearch"
          value={query}
          onChange={setQuery}
          placeholder={t('搜索名称或标签')}
          label={t('搜索名称或标签')}
          icon={<Search className="size-3.5" aria-hidden="true" />}
          className="w-[min(320px,100%)]"
        />
        <select
          id="libraryKind"
          aria-label={t('素材类型')}
          value={kind}
          onChange={event => setKind(event.target.value)}
          className="w-auto"
        >
          {KINDS.map(option => (
            <option key={option.value} value={option.value}>
              {t(option.label)}
            </option>
          ))}
        </select>
        <span id="libraryCount" className="ml-auto text-xs text-fg-3 tabular-nums">
          {items.length}{t(' 项')}
        </span>
      </div>

      <section
        id="libraryList"
        ref={listRef}
        aria-label={t('本机音频')}
        className="surface-list flex min-w-0 flex-col divide-y divide-line overflow-hidden"
      >
        {items.map(item => (
          <article key={item.id} className="library-row flex flex-wrap items-center gap-4 px-4 py-3.5">
            <span
              aria-hidden="true"
              className={cn(
                'flex size-10 flex-none items-center justify-center rounded-lg border border-line bg-raised',
                item.kind === 'music' ? 'text-accent' : 'text-ai',
              )}
            >
              {item.kind === 'music' ? <Music className="size-5" /> : <Volume2 className="size-5" />}
            </span>
            <div className="min-w-0 flex-1">
              <h3 className="truncate text-[13.5px] font-medium text-fg">{item.name}</h3>
              <p className="mt-1 truncate text-xs text-fg-3">
                {[item.kind === 'music' ? t('配乐') : t('音效'), item.built_in ? t('内置') : t('已导入'), ...item.tags].join(' · ')}
              </p>
            </div>
            <audio
              controls
              preload="none"
              src={`/api/library/${item.id}/media`}
              aria-label={`${t('试听 ')}${item.name}`}
              onPlay={event => pauseOthers(event.currentTarget)}
              className="h-[var(--control-lg)] w-72 flex-none"
            />
            {!item.built_in && (
              <IconButton
                label={`${t('删除 ')}${item.name}`}
                disabled={locked || !library}
                onClick={() => void remove(item)}
              >
                <Trash2 className="size-4" aria-hidden="true" />
              </IconButton>
            )}
          </article>
        ))}

        {!items.length && (
          <EmptyState
            icon={library?.length ? <Search size={24} /> : <Music size={32} />}
            title={library?.length ? t('没有匹配的音频。') : t('还没有音频。')}
            description={
              library?.length
                ? t('换一个关键词，或把类型改回「所有类型」。')
                : undefined
            }
          />
        )}
      </section>

      <ImportDialog open={importOpen} onOpenChange={setImportOpen} />
    </section>
  );
}
