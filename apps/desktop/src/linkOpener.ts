import { createContext } from "react";

/**
 * Where a link followed in a conversation opens: as
 * a page of the panel where the browser's setting says so, else in the
 * person's own browser. True where it opened, so the click goes no further.
 */
export const LinkOpener = createContext<((url: string) => boolean) | undefined>(undefined);
