import { useEffect, useRef } from 'react';
import { ConfirmHost, ToastHost } from '@/components/ui/feedback';
import { TooltipProvider } from '@/components/ui/Tooltip';
import { AppShell } from '@/components/AppShell';
import { ProjectDialogs } from '@/features/projects/ProjectDialogs';
import { GuideDialog } from '@/features/guide/GuideDialog';
import { CoverDialog } from '@/features/covers/CoverDialog';
import { DialogueDialog } from '@/features/dialogue/DialogueDialog';
import { LibraryPage } from '@/features/library/LibraryPage';
import { PromptsPage } from '@/features/prompts/PromptsPage';
import { ProjectsPage } from '@/features/projects/ProjectsPage';
import { SettingsPage } from '@/features/settings/SettingsPage';
import { SkillReviewDialog } from '@/features/studio/SkillReviewDialog';
import { StudioPage } from '@/features/studio/StudioPage';
import { SubtitlesPage } from '@/features/subtitles/SubtitlesPage';
import { useLocale } from '@/lib/i18n';
import { useHashRoute } from '@/lib/router';
import { useApp } from '@/store/app';
import { guideSeen, useGuide } from '@/store/guide';
import { useLive } from '@/store/live';

export default function App() {
  const page = useHashRoute();
  const busy = useApp(state => state.busy);
  // Every t() call is evaluated while rendering, so a language change remounts
  // the tree; module state (stores) survives, transient form state does not.
  const locale = useLocale(state => state.locale);
  const main = useRef<HTMLElement>(null);

  useEffect(() => {
    void useApp.getState().refreshSettings(true).then(() => {
      // Show the guide once, after the workspace is known, so its checks are real.
      if (!guideSeen()) useGuide.getState().openGuide();
    });
  }, []);

  // The desktop sidecar can start or finish a sign-in after the first catalog
  // read; reload providers when it reports a change.
  useEffect(() => {
    const bridge = window.cutbotDesktop?.magpie;
    if (!bridge) return;
    const off = bridge.onChanged(() => {
      void useApp.getState().refreshProviderCatalog();
    });
    void bridge.status().then(status => {
      if (status.running) void useApp.getState().refreshProviderCatalog();
    }).catch(() => {});
    return off;
  }, []);

  // Electron draws its own window buttons over the page; report the overlay area.
  useEffect(() => {
    const overlay = (navigator as Navigator & { windowControlsOverlay?: EventTarget & { visible: boolean } })
      .windowControlsOverlay;
    const sync = () => document.documentElement.classList.toggle('window-controls', !!overlay?.visible);
    overlay?.addEventListener('geometrychange', sync);
    sync();
    return () => overlay?.removeEventListener('geometrychange', sync);
  }, []);

  // A live FilmCraft mirror only captures frames while the studio is visible.
  useEffect(() => {
    const resume = () => useLive.getState().resume();
    document.addEventListener('visibilitychange', resume);
    return () => document.removeEventListener('visibilitychange', resume);
  }, []);

  useEffect(() => {
    main.current?.scrollTo(0, 0);
    window.scrollTo(0, 0);
    useLive.getState().resume();
  }, [page]);

  return (
    <TooltipProvider>
      <div className="relative flex h-full min-h-0 flex-col bg-app">
        {busy && <div className="busy-bar" role="presentation" />}
        <AppShell key={locale}>
          <main ref={main} className="app-main min-h-0 min-w-0 overflow-auto">
            {page === 'projects' && <ProjectsPage />}
            {page === 'studio' && <StudioPage />}
            {page === 'subtitles' && <SubtitlesPage />}
            {page === 'library' && <LibraryPage />}
            {page === 'prompts' && <PromptsPage />}
            {page === 'settings' && <SettingsPage />}
          </main>
        </AppShell>
        <ProjectDialogs />
        <GuideDialog />
        <DialogueDialog />
        <CoverDialog />
        <SkillReviewDialog />
        <ConfirmHost />
        <ToastHost />
      </div>
    </TooltipProvider>
  );
}
