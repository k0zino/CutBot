/** Use the launcher artwork without its tile, so the C follows the toolbar ink. */
export function BrandMark({ size = 22 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="18 17 94 94" fill="currentColor" aria-hidden="true" className="shrink-0 text-fg">
      <use href="/cutbot.svg#mark" />
    </svg>
  );
}
