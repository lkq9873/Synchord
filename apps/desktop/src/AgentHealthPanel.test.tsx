import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { AgentHealthPanel } from "./AgentHealthPanel";
import { AUTH_METHOD_TEXT } from "./agentdText";
import { reportedMoment, resetMoment } from "./QuotaMeters";
import { LOCALES, uiTextFor } from "./i18n";
import { LocaleProvider } from "./locale";

describe("AgentHealthPanel", () => {
  it("renders whitelisted auth state and honest unknown status", () => {
    const html = renderToStaticMarkup(
      <AgentHealthPanel
        agents={[
          { id: "claude", name: "Claude Code", available: true, version: "2.1", path: "/claude", capabilities: [], models: [], reasoningEfforts: [] },
          { id: "muse", name: "Muse Code", available: true, version: "0.2", path: "/muse", capabilities: [], models: [], reasoningEfforts: [] },
        ]}
        checking={false}
        health={[
          { id: "claude", available: true, auth: "signed_in", authMethod: "Claude account", subscription: "Claude Pro", quotas: [{ label: "Seven day", remainingPercent: 2 }], detail: "Signed in.", actions: [{ id: "sign_out", label: "Sign out", description: "Native logout", destructive: true }] },
          { id: "muse", available: true, auth: "unknown", quotas: [], detail: "No safe auth status.", actions: [] },
        ]}
        onAction={() => undefined}
      />,
    );
    expect(html).toContain("Claude account · Claude Pro");
    expect(html).toContain("Sign-in status unavailable");
    expect(html).toContain("Subscription allowance");
    expect(html).toContain("Not reported");
    expect(html).toContain("7 days");
    expect(html).toContain("98% used");
    expect(html).toContain("Quota low");
    expect(html).toContain("Sign out");
  });

  it("shows every model's allowance for Antigravity, whose account is not exhausted because one model is", () => {
    const antigravity = { id: "antigravity" as const, name: "Antigravity", available: true, capabilities: [], models: [], reasoningEfforts: [] };
    const models = Array.from({ length: 14 }, (_, index) => ({ label: `Model ${index + 1}.`, remainingPercent: index === 3 ? 0 : 60 }));
    const signedIn = { id: "antigravity" as const, available: true, auth: "signed_in" as const, authMethod: "Google account", subscription: "Google AI Pro", quotas: models, detail: "", actions: [] };
    const html = renderToStaticMarkup(<AgentHealthPanel agents={[antigravity]} checking={false} health={[signedIn]} onAction={() => undefined} />);
    for (const index of [1, 4, 5, 14]) expect(html).toContain(`Model ${index}.`);
    expect(html).toContain("Google account · Google AI Pro");
    // Signed in needs nothing of the person: no state beside the name.
    expect(html).not.toContain('class="agent-health-state"');
    expect(html).not.toContain("Quota exhausted");
    // Every model used up is the account used up.
    const spent = renderToStaticMarkup(<AgentHealthPanel agents={[antigravity]} checking={false} onAction={() => undefined}
      health={[{ ...signedIn, quotas: models.map((model) => ({ ...model, remainingPercent: 0 })) }]} />);
    expect(spent).toContain("Quota exhausted");
    // Another Agent's windows are its account's: one of them spent is the account spent.
    const claude = renderToStaticMarkup(<AgentHealthPanel agents={[]} checking={false} onAction={() => undefined}
      health={[{ id: "claude", available: true, auth: "signed_in", quotas: [{ label: "Five hour", remainingPercent: 0 }, { label: "Seven day", remainingPercent: 60 }], detail: "", actions: [] }]} />);
    expect(claude).toContain("Quota exhausted");
  });

  it("says every account as its kind and its plan's whole name, the windows by their length", () => {
    const signedIn = (id: "codex" | "claude" | "antigravity" | "grok" | "muse", authMethod: string, subscription: string) =>
      ({ id, available: true, auth: "signed_in" as const, authMethod, subscription, quotas: [], detail: "", actions: [] });
    const html = renderToStaticMarkup(<LocaleProvider locale="zh-Hans"><AgentHealthPanel agents={[]} checking={false} onAction={() => undefined} health={[
      signedIn("codex", "ChatGPT", "ChatGPT Plus"),
      signedIn("claude", "Claude account", "Claude Pro"),
      { ...signedIn("antigravity", "Google account", "Google AI Pro"), quotas: [{ label: "Five hour · Gemini 3.8 Flash", remainingPercent: 94 }, { label: "Gemini 4 Argon" }] },
      signedIn("grok", "SpaceXSI account", "SuperGrok"),
      signedIn("muse", "Meta account", "Muse Code High Usage"),
    ]} /></LocaleProvider>);
    for (const line of ["ChatGPT 账号 · ChatGPT Plus", "Claude 账号 · Claude Pro", "Google 账号 · Google AI Pro", "SpaceXSI 账号 · SuperGrok", "Meta 账号 · Muse Code High Usage"]) {
      expect(html).toContain(line);
    }
    // Antigravity's pool is named by its window where the service measured one; the model alone where not.
    expect(html).toContain("5 小时 · Gemini 3.8 Flash");
    // A pool that reports nothing is named once, quietly, not drawn as an empty meter.
    expect(html).toContain("Gemini 4 Argon 未提供");
    expect(html.match(/role="meter"/g)).toHaveLength(1);
    // A sign-in kind agentd names that this does not know is shown as given.
    const other = renderToStaticMarkup(<LocaleProvider locale="zh-Hans"><AgentHealthPanel agents={[]} checking={false} onAction={() => undefined}
      health={[signedIn("claude", "Amazon Bedrock", "")]} /></LocaleProvider>);
    expect(other).toContain("Amazon Bedrock");
  });

  it("offers to install Antigravity's desktop server where its reading says it is missing", () => {
    const missing = { id: "antigravity" as const, available: false, auth: "unknown" as const, quotas: [], detail: "Antigravity's desktop server component is not installed", actions: [] };
    const offered = renderToStaticMarkup(<AgentHealthPanel agents={[]} checking={false} health={[missing]} onAction={() => undefined} onInstall={() => undefined} />);
    expect(offered).toContain("Install…");
    expect(offered).toContain("about 180 MB");
    // Nowhere to send the reader: nothing is offered.
    expect(renderToStaticMarkup(<AgentHealthPanel agents={[]} checking={false} health={[missing]} onAction={() => undefined} />)).not.toContain("Install…");
    // Installed: only its own actions.
    expect(renderToStaticMarkup(<AgentHealthPanel agents={[]} checking={false} health={[{ ...missing, available: true, auth: "signed_out" }]} onAction={() => undefined} onInstall={() => undefined} />)).not.toContain("Install…");
  });

  it.each(LOCALES)("explains missing Muse billing evidence and API-key precedence in %s", (locale) => {
    const text = uiTextFor(locale).museBilling;
    for (const authMethod of [undefined, "META_API_KEY"]) {
      const html = renderToStaticMarkup(
        <LocaleProvider locale={locale}>
          <AgentHealthPanel agents={[]} checking={false} health={[
            { id: "muse", available: true, auth: "unknown", authMethod, quotas: [], detail: "Installed", actions: [] },
          ]} onAction={() => undefined} />
        </LocaleProvider>,
      );
      expect(html).toContain(text.allowance);
      expect(html).toContain(text.unknown);
      expect(html).not.toContain(text.afterReply);
      expect(html).toContain("/status");
      expect(html).toContain("BILLING");
      expect(html).toContain("https://dev.meta.ai/docs/muse-code/subscriptions");
      expect(html.includes(renderToStaticMarkup(<p>{text.override}</p>))).toBe(authMethod !== undefined);
      expect(html).not.toContain("% used");
      expect(html).not.toContain("Subscription · Muse Code Everyday Usage");
    }
  });

  it.each(LOCALES)("says a signed-in Muse Code reports its allowance with a reply, in %s", (locale) => {
    const text = uiTextFor(locale);
    const html = renderToStaticMarkup(
      <LocaleProvider locale={locale}>
        <AgentHealthPanel agents={[]} checking={false} health={[
          { id: "muse", available: true, auth: "signed_in", authMethod: "Meta account", quotas: [], detail: "Muse Code reports a Meta account sign-in.", actions: [] },
        ]} onAction={() => undefined} />
      </LocaleProvider>,
    );
    expect(html).toContain(AUTH_METHOD_TEXT[locale]["Meta account"]);
    expect(html).not.toContain('class="agent-health-state"');
    expect(html).toContain(text.museBilling.afterReply);
    expect(html).not.toContain(text.museBilling.unknown);
    expect(html).toContain("Muse Code reports a Meta account sign-in.");
    expect(html.includes(renderToStaticMarkup(<p>{text.museBilling.override}</p>))).toBe(false);
  });

  /** Muse reports its plan only with a model call: the card shows the last
   *  reading and when Muse reported it, and a window that has reset since
   *  as reset, not at its old share. */
  it("shows Muse Code's last reading with its time, and a window reset since", () => {
    const observedAt = Date.now() - 7_200_000;
    const past = Math.floor((Date.now() - 3_600_000) / 1000);
    const future = Math.floor((Date.now() + 86_400_000) / 1000);
    const html = renderToStaticMarkup(
      <AgentHealthPanel agents={[]} checking={false} health={[
        { id: "muse", available: true, auth: "signed_in", authMethod: "Meta account", quotasObservedAtMs: observedAt, detail: "Signed in.", actions: [],
          quotas: [{ label: "Five hour", resetsAt: `Unix ${past}` }, { label: "Weekly", usedPercent: 12, remainingPercent: 88, resetsAt: `Unix ${future}` }] },
      ]} onAction={() => undefined} />,
    );
    expect(html).toContain(`as of ${reportedMoment(observedAt, Date.now(), "en")}`);
    expect(html).toContain("Not reported since its reset");
    expect(html).toContain(uiTextFor("en").account.quotaResetAt.replace("{time}", resetMoment(past * 1000, Date.now(), "en")));
    expect(html).toContain("7 days 12% used");
    expect(html).not.toContain(uiTextFor("en").museBilling.afterReply);
  });

  it("renders the used share and reset time through the shared quota component", () => {
    const resetsAt = new Date(1788087735 * 1000).toISOString();
    const expected = new Intl.DateTimeFormat("en", { dateStyle: "medium", timeStyle: "short" }).format(1788087735 * 1000);
    const html = renderToStaticMarkup(
      <AgentHealthPanel
        agents={[]}
        checking={false}
        health={[
          { id: "claude", available: true, auth: "signed_in", quotas: [{ label: "Five hour", usedPercent: 90, resetsAt }], detail: "Signed in.", actions: [] },
        ]}
        onAction={() => undefined}
      />,
    );
    expect(html).toContain("5 hours");
    expect(html).toContain("5 hours 90% used");
    expect(html).toContain(`Resets ${resetMoment(1788087735 * 1000, Date.now(), "en")}`);
    expect(expected).toBeTruthy();
  });

  it("renders no quota rows when the account reports no windows", () => {
    const html = renderToStaticMarkup(
      <AgentHealthPanel
        agents={[]}
        checking={false}
        health={[
          { id: "claude", available: true, auth: "signed_in", quotas: [], detail: "Signed in.", actions: [] },
        ]}
        onAction={() => undefined}
      />,
    );
    expect(html).not.toContain("agent-account-quotas");
    expect(html).not.toContain("quota-window");
  });

  it("says why an account shows no windows when the service could tell, but not a sign-in's when there is none", () => {
    const signIn = { id: "sign_in" as const, label: "Sign in", description: "", destructive: false };
    const panel = (auth: "signed_in" | "signed_out", authMethod?: string) => renderToStaticMarkup(
      <AgentHealthPanel agents={[]} checking={false} onAction={() => undefined}
        health={[{ id: "claude", available: true, auth, authMethod, quotas: [], quotasUnavailableReason: "unavailable_for_auth", detail: "", actions: [signIn] }]} />,
    );
    // In plain words, with signing in again beside them.
    expect(panel("signed_in", "Claude account")).toContain("This sign-in can&#x27;t read your plan&#x27;s allowance. Signing in again usually brings it back.");
    expect(panel("signed_in", "Claude account")).toContain(">Sign in again</button>");
    expect(panel("signed_in")).toContain(">Sign in again</button>");
    expect(panel("signed_in")).not.toContain("quota-meter ");
    // An API key has no plan allowance to read: no sign-in would bring one.
    expect(panel("signed_in", "API key")).toContain("Signed in with API key, Claude Code reports no plan allowance.");
    expect(panel("signed_in", "API key")).not.toContain("Sign in again");
    // Signed out, "Sign in needed" says it; no sign-in is left to blame (the UI audit of 2026-11-21).
    expect(panel("signed_out")).not.toContain("plan&#x27;s allowance");
  });

  it("keeps Muse billing advice scoped to an installed Muse Code", () => {
    for (const item of [
      { id: "muse" as const, available: false },
      { id: "claude" as const, available: true },
    ]) {
      const html = renderToStaticMarkup(<AgentHealthPanel agents={[]} checking={false} health={[
        { ...item, auth: "unknown", quotas: [], detail: "Observed detail", actions: [] },
      ]} onAction={() => undefined} />);
      expect(html).toContain("Observed detail");
      expect(html).not.toContain("muse-billing-note");
    }
  });
});
