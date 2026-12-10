import { EN_CORE } from './messages.en.core';
import { EN_EXTRA } from './messages.en.extra';
import { EN_EXTRA2 } from './messages.en.extra2';
import { EN_EXTRA3 } from './messages.en.extra3';
import { EN_FLOWS } from './messages.en.flows';
import { EN_GUIDE } from './messages.en.guide';
import { EN_PAGES } from './messages.en.pages';
import { EN_PLAIN } from './messages.en.plain';
import { EN_STUDIO } from './messages.en.studio';
import { EN_TABLES } from './messages.en.tables';

/**
 * English dictionary, keyed by the Chinese source string.
 *
 * Keys come from `t('…')` call sites; anything missing falls back to the
 * Chinese text. Split by area so a new feature is easy to spot.
 */
export const EN: Record<string, string> = {
  ...EN_CORE,
  ...EN_STUDIO,
  ...EN_PAGES,
  ...EN_FLOWS,
  ...EN_TABLES,
  ...EN_EXTRA,
  ...EN_EXTRA2,
  ...EN_EXTRA3,
  ...EN_PLAIN,
  ...EN_GUIDE,
};
