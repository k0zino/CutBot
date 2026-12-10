type Handler<T> = (value: T) => void;

export interface Bus<T> {
  emit: (value: T) => void;
  on: (handler: Handler<T>) => () => void;
}

/**
 * Tiny pub/sub for values that change every frame (playhead, native selection).
 * React state would re-render the whole timeline on each timeupdate; subscribers
 * write to the DOM directly instead.
 */
export function createBus<T>(): Bus<T> {
  const handlers = new Set<Handler<T>>();
  return {
    emit: value => handlers.forEach(handler => handler(value)),
    on: handler => {
      handlers.add(handler);
      return () => handlers.delete(handler);
    },
  };
}

/** Playhead position in ticks, emitted by the monitor on every timeupdate. */
export const playheadBus = createBus<number>();
/** Clip ids FilmCraft reports as selected in a live session. */
export const nativeSelectionBus = createBus<number[]>();

/** Commands the title-bar menu sends to whichever page owns the action. */
export type StudioCommand =
  | 'marker'
  | 'handoff'
  | 'cover'
  | 'voice'
  | 'reload-native';

export const studioBus = createBus<StudioCommand>();
export const narrationReviewBus = createBus<{ projectId: string; frame: number }>();
