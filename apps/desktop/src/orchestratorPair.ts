import type { SessionConfigOption } from "./generated/SessionConfigOption";

/**
 * Antigravity's Orchestrator plans with one model and carries the plan out
 * with another, or with the same one at another effort: to its server each
 * effort of a model is a model of its own, and the same one twice is
 * refused. What one side cannot take beside the other is worked out here,
 * for the start page and a conversation alike, so that it is greyed with its
 * reason rather than refused once chosen.
 */
export type OrchestratorSide = "plan" | "execution";

/** The side a choice is taken on, and whether that is its effort or a model that has only one. */
export interface OrchestratorTaken { side: OrchestratorSide; what: "effort" | "model" }

const SIDES: readonly OrchestratorSide[] = ["plan", "execution"];
const beside = (side: OrchestratorSide): OrchestratorSide => side === "plan" ? "execution" : "plan";
const modelOf = (side: OrchestratorSide) => `orchestrator_${side}_model`;
const effortOf = (side: OrchestratorSide) => `orchestrator_${side}_effort`;

/** The effort a model runs at where none is chosen: its id ends in it ("Gemini 4 Carbon (Medium)"). */
export function ownEffort(model: string, efforts: readonly string[]): string | undefined {
  const id = model.toLowerCase();
  return efforts.find((effort) => id.endsWith(` (${effort.toLowerCase()})`));
}

/** The choices of each of the Orchestrator's rows that its other side rules out, by option and value. */
export function orchestratorTaken(options: readonly SessionConfigOption[]): Record<string, Record<string, OrchestratorTaken>> {
  const find = (id: string) => options.find((option) => option.id === id);
  const taken: Record<string, Record<string, OrchestratorTaken>> = {};
  for (const side of SIDES) {
    const other = beside(side);
    const model = find(modelOf(side)), theirs = find(modelOf(other));
    // The Agent's default is not known until the conversation starts.
    if (!model || !theirs || !theirs.currentValue) continue;
    const effort = find(effortOf(side)), theirEffort = find(effortOf(other));
    // A model with a single effort fits one side only. One with several is
    // offered, at another effort than the other side's.
    if (!theirEffort) taken[model.id] = { [String(theirs.currentValue)]: { side: other, what: "model" } };
    const name = (option: SessionConfigOption) => option.choices.find((choice) => choice.value === option.currentValue)?.name;
    if (!effort || !theirEffort || !model.currentValue || name(model) === undefined || name(model) !== name(theirs)) continue;
    const runs = (of: SessionConfigOption, tiers: SessionConfigOption, value: string) =>
      value || ownEffort(String(of.currentValue), tiers.choices.map((choice) => choice.value).filter(Boolean));
    const used = runs(theirs, theirEffort, String(theirEffort.currentValue));
    if (used === undefined) continue;
    taken[effort.id] = Object.fromEntries(effort.choices
      .filter((choice) => runs(model, effort, choice.value) === used)
      .map((choice) => [choice.value, { side: other, what: "effort" }]));
  }
  return taken;
}

/**
 * The start page's Orchestrator choices after one changes. A model's effort
 * is its own, so another model starts on its default; the one the other side
 * has already, where that default is the effort used there, takes the next:
 * up for the plan and down for what carries it out, or else the other way.
 */
export function chooseOrchestrator(
  current: Readonly<Record<string, string>>, id: string, value: string, effortsOf: (model: string) => readonly string[],
): Record<string, string> {
  const next: Record<string, string> = { ...current, [id]: value };
  const side = SIDES.find((each) => modelOf(each) === id);
  if (!side) return next;
  next[effortOf(side)] = "";
  if (!value || next[modelOf(beside(side))] !== value) return next;
  const efforts = effortsOf(value);
  const own = ownEffort(value, efforts);
  if (own === undefined || (next[effortOf(beside(side))] || own) !== own) return next;
  const at = efforts.indexOf(own);
  const [up, down] = [efforts[at + 1], efforts[at - 1]];
  next[effortOf(side)] = (side === "plan" ? up ?? down : down ?? up) ?? "";
  return next;
}
