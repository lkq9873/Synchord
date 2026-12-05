import type { SessionEvent } from "./generated/SessionEvent";
import type { TurnStatus } from "./generated/TurnStatus";
import { workflowTurns, type WorkflowTurn } from "./workflowPresentation";
import type { SequentialRun, SequentialStepStatus } from "./sequentialWorkflow";

export type AlignedOutcomeStatus =
  | SequentialStepStatus
  | "waiting_approval"
  | "exited";

export interface AlignedOutcome {
  key: string;
  label: string;
  role?: "implement" | "review" | "revise";
  sessionId: string;
  agentName: string;
  workspacePath: string;
  status: AlignedOutcomeStatus;
  prompt?: string;
  response?: string;
  turnId?: string;
  error?: string;
}

export interface AlignmentSessionInput {
  sessionId: string;
  agentName: string;
  title: string;
  workspacePath: string;
  events: SessionEvent[];
  status?: AlignedOutcomeStatus;
  turnId?: string;
  error?: string;
}

export function mapTurnToAlignedStatus(status: TurnStatus, hadProtocolError = false): AlignedOutcomeStatus {
  if (status === "cancelled") return "cancelled";
  if (status === "failed") return "failed";
  if (status === "completed" && hadProtocolError) return "partial_failed";
  if (status === "completed") return "succeeded";
  return "running";
}

export function turnHadProtocolError(events: SessionEvent[], turnId?: string): boolean {
  return events.some((event) => event.event.type === "protocol_error" && (!turnId || event.turnId === turnId));
}

export function alignFanoutResults(sessions: AlignmentSessionInput[]): AlignedOutcome[] {
  return sessions.map((session) => {
    const turns = workflowTurns(session.events);
    const turn = session.turnId
      ? turns.find((item) => item.turnId === session.turnId)
      : turns.at(-1);
    const status = session.status ?? alignedTurnStatus(session.events, turn);
    return {
      key: session.sessionId,
      label: session.title,
      sessionId: session.sessionId,
      agentName: session.agentName,
      workspacePath: session.workspacePath,
      status,
      prompt: turn?.prompt,
      response: turn?.response,
      turnId: turn?.turnId ?? session.turnId,
      error: session.error,
    };
  });
}

export function alignSequentialResults(
  run: SequentialRun,
  sessions: AlignmentSessionInput[],
): AlignedOutcome[] {
  const byId = new Map(sessions.map((session) => [session.sessionId, session]));
  return run.steps.map((step, index) => {
    const session = byId.get(step.sessionId);
    const turns = session ? workflowTurns(session.events) : [];
    const turn = step.turnId ? turns.find((item) => item.turnId === step.turnId) : undefined;
    return {
      key: step.id,
      label: `${index + 1}. ${stepLabel(step.role)}`,
      role: step.role,
      sessionId: step.sessionId,
      agentName: session?.agentName ?? step.sessionId.slice(0, 8),
      workspacePath: session?.workspacePath ?? step.workspacePath,
      status: step.status,
      prompt: turn?.prompt,
      response: turn?.response,
      turnId: step.turnId,
      error: step.error,
    };
  });
}

function alignedTurnStatus(events: SessionEvent[], turn?: WorkflowTurn): AlignedOutcomeStatus {
  if (!turn) return "pending";
  if (!turn.status) return "running";
  return mapTurnToAlignedStatus(turn.status as TurnStatus, turnHadProtocolError(events, turn.turnId));
}

function stepLabel(role: "implement" | "review" | "revise"): string {
  if (role === "implement") return "Implement";
  if (role === "review") return "Review";
  return "Revise";
}
