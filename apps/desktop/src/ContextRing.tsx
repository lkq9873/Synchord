import { contextTone, formatTokens, type ContextReading } from "./contextUsage";

/**
 * How much of the model's context window this session is holding.
 *
 * Rendered only when there is a reading. Antigravity reports tokens without a
 * window and Muse reports neither, so for two of the five Agents this control
 * is simply absent rather than empty or estimated.
 */
export function ContextRing({ reading, label }: { reading: ContextReading; label: string }) {
  const tone = contextTone(reading.fraction);
  const radius = 7;
  const circumference = 2 * Math.PI * radius;
  const percent = Math.round(reading.fraction * 100);
  return (
    <span
      className={`context-ring ${tone}`}
      role="img"
      aria-label={`${label}: ${percent}% (${reading.used} / ${reading.size})`}
      title={`${label}\n${formatTokens(reading.used)} / ${formatTokens(reading.size)} · ${percent}%`}
    >
      <svg aria-hidden="true" viewBox="0 0 18 18">
        <circle className="context-ring-track" cx="9" cy="9" r={radius} />
        <circle
          className="context-ring-value"
          cx="9"
          cy="9"
          r={radius}
          strokeDasharray={`${circumference * reading.fraction} ${circumference}`}
        />
      </svg>
      <span className="context-ring-value-text">{formatTokens(reading.used)}</span>
    </span>
  );
}
