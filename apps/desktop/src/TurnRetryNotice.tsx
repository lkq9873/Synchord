import { useUiText } from "./locale";
import type { TurnRetry } from "./sessionHydration";

/** Report the native scheduled backoff without inventing a live countdown. */
export function TurnRetryNotice({ retry }: { retry: TurnRetry }) {
  const text = useUiText().turnRetry;
  return <div className="turn-retry-notice" role="status" aria-live="polite">
    <strong>{text.title}</strong>
    <span>{text.detail(retry.next_attempt, retry.max_attempts, Math.ceil(retry.delay_ms / 1000))}</span>
    <p>{retry.reason}</p>
    <small>{text.note}</small>
  </div>;
}
