/** A quiet timeline for the drop target. All colours follow the editor theme. */
export function EmptyTimeline() {
  return (
    <svg viewBox="0 0 292 112" width="292" height="112" aria-hidden="true" className="empty-timeline">
      <g stroke="currentColor" strokeWidth="1" fill="none">
        <path d="M15 24.5h262M15 62.5h262M15 89.5h262" opacity=".16" />
        {Array.from({ length: 31 }, (_, i) => (
          <path key={i} opacity={i % 5 ? .32 : .6} d={`M${26.5 + i * 8} 19v-${i % 5 ? 3 : 6}`} />
        ))}
        <g fill="currentColor" fillOpacity=".08" strokeOpacity=".43">
          <rect x="34.5" y="31.5" rx="3" width="65" height="25" />
          <rect x="104.5" y="31.5" rx="3" width="90" height="25" fill="var(--color-accent)" fillOpacity=".12"
            stroke="var(--color-accent)" strokeOpacity=".64" />
          <rect x="199.5" y="31.5" rx="3" width="55" height="25" />
          <rect x="55.5" y="68.5" rx="3" width="176" height="15" />
        </g>
        <path d="M62 39v10l9-5zM223 39v10l9-5z" fill="currentColor" opacity=".38" />
        <path d="M132 39v10l9-5z" stroke="var(--color-accent)" fill="var(--color-accent)" fillOpacity=".65" />
        <g strokeOpacity=".5">
          {Array.from({ length: 40 }, (_, i) => {
            const h = [3, 6, 4, 8, 7, 4, 2, 4, 3, 6, 2, 3, 5, 9, 4, 3, 6][i % 17];
            return <path key={i} d={`M${65.5 + i * 4} ${76 - h / 2}v${h}`} />;
          })}
        </g>
      </g>
      <path fill="var(--color-accent)" d="M158 8h10v7l-4 4v81h-2V19l-4-4z" />
    </svg>
  );
}
