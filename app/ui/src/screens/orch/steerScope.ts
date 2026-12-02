// Which project and run a message box steers, said beside the box (V08): the same box looks the same whichever run it is
// pointed at, so the names have to be on screen next to it. A screen that knows them provides them; a box reads them.
import { createContext, useContext } from "react";

export type SteerScope = { project: string; run: string | null };
export const SteerScopeContext = createContext<SteerScope | null>(null);
export const useSteerScope = () => useContext(SteerScopeContext);
