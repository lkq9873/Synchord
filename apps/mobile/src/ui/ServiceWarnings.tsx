import { useMemo, useState } from "react";
import { announcementsOf } from "../../../desktop/src/announcements";
import type { SessionEvent } from "../../../desktop/src/generated/SessionEvent";
import { serviceMessage } from "../../../desktop/src/serviceText";
import { Banner } from "./kit";
import { useLocale, useStrings } from "./strings";

/**
 * A warning the service gives about the conversation itself, outside any
 * turn -- that it reopened with the settings Synchord kept, not the ones its
 * saved record showed -- above the composer as on the desktop
 * (`announcements.ts`): in the reader's language, until the next turn starts
 * or it is put away. The Agent's own announcements stay the desktop's.
 */
export function ServiceWarnings({ events }: { events: readonly SessionEvent[] }) {
  const locale = useLocale(), strings = useStrings();
  const [putAway, setPutAway] = useState<readonly string[]>([]);
  const warnings = useMemo(() => announcementsOf(events).filter((warning) => warning.service && !putAway.includes(warning.id)), [events, putAway]);
  return <>{warnings.map((warning) => <Banner key={warning.id} tone="warn" icon="alert" title={serviceMessage(locale, warning.message)}
    onDismiss={() => setPutAway((ids) => [...ids, warning.id])} dismissLabel={strings.common.dismiss} />)}</>;
}
