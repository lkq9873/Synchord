/**
 * The real `agentd` process, adapted to the supervisor's minimal interface.
 *
 * Everything platform-specific lives here and at the probe: the `wsl.exe`
 * wrapper, the hidden Windows child, and the escalation from "asked to stop" to
 * "stopped". `agentd` itself is started the same way on both hosts and knows
 * about neither.
 */
import { spawn, type ChildProcessByStdio } from "node:child_process";
import type { Readable, Writable } from "node:stream";

import type { AgentEnvironment } from "../../src/desktopHostContract";
import { agentdSpawnPlan } from "./agentdCommand";
import type { ServiceProcess } from "./agentdBridge";

/**
 * Windows shows a console window for a child unless told not to.
 *
 * The Tauri host passed `CREATE_NO_WINDOW` for exactly this; `windowsHide` is
 * Node's spelling of the same flag. Without it every connection flashes a
 * terminal, which was a reported defect on the previous host.
 */
const WINDOWS_HIDE = true;

/** How long a service gets to exit on its own before it is killed outright. */
const HARD_KILL_AFTER_MS = 2_000;

type PipedChild = ChildProcessByStdio<Writable, Readable, Readable>;

export function spawnAgentdService(distro: string | undefined, agentdPath: string, environment?: AgentEnvironment): ServiceProcess {
  const plan = agentdSpawnPlan(process.platform, distro, agentdPath, environment);
  const child = spawn(plan.program, plan.args, {
    stdio: ["pipe", "pipe", "pipe"],
    windowsHide: WINDOWS_HIDE,
    shell: false,
    ...(plan.env ? { env: plan.env } : {}),
  }) as PipedChild;
  return adoptService(child);
}

export function adoptService(child: PipedChild): ServiceProcess {
  let hardKill: ReturnType<typeof setTimeout> | undefined;
  child.once("exit", () => {
    if (hardKill) clearTimeout(hardKill);
    hardKill = undefined;
  });
  return {
    stdin: child.stdin,
    stdout: child.stdout,
    stderr: child.stderr,
    get pid() {
      return child.pid;
    },
    onExit(listener) {
      child.once("exit", (code, signal) => listener(code, signal));
    },
    onError(listener) {
      child.on("error", listener);
    },
    kill() {
      if (child.exitCode !== null || child.signalCode !== null) return;
      child.kill();
      if (hardKill) return;
      // A `wsl.exe` that ignores the first signal would otherwise be left
      // running with the app gone. The bounded escalation is the host's job:
      // killing the wrapper is not proof the Linux side ended, so the graceful
      // `agentd.shutdown` and the stdin EOF happen before this is ever reached.
      hardKill = setTimeout(() => {
        hardKill = undefined;
        try {
          child.kill("SIGKILL");
        } catch {
          // Already gone between the check and the signal.
        }
      }, HARD_KILL_AFTER_MS);
      hardKill.unref?.();
    },
  };
}
