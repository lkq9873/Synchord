import { createContext, useContext, useState, useSyncExternalStore } from "react";
import { TaskShelf, type TaskShelfView } from "./taskShelf";

/** The app's record of the Tasks page; without one, the page keeps its own while it is shown. */
export const TaskShelfContext = createContext<TaskShelf | undefined>(undefined);

export function useTaskShelf(): [TaskShelf, TaskShelfView] {
  const provided = useContext(TaskShelfContext);
  const [own] = useState(() => new TaskShelf());
  const shelf = provided ?? own;
  return [shelf, useSyncExternalStore(shelf.subscribe, shelf.snapshot, shelf.snapshot)];
}
