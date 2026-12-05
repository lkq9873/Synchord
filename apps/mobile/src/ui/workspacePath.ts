import { createContext } from "react";

/**
 * The project folder the conversation works in: a step names its files from
 * there, as the desktop's rows do (`stepWords`), not by their whole path.
 */
export const WorkspacePath = createContext<string | undefined>(undefined);
