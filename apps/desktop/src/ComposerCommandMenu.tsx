import { useEffect } from "react";

import { entrySummary, matchedAlias, type ComposerMenuEntry } from "./composerCommands";
import { Icon } from "./Icon";
import { useUiText } from "./locale";

export function composerMenuOptionId(listId: string, index: number): string {
  return `${listId}-option-${index}`;
}

/**
 * The `/` menu: one compact line per command or skill, and one detail pane for
 * the entry under the keyboard or pointer.
 *
 * Rows carry a name and the first sentence of the description; everything
 * that only matters once you are looking at one entry -- the full text, usage,
 * aliases, source, where it runs, why it cannot -- lives in the detail pane.
 * The textarea keeps focus throughout, so typing keeps filtering; App owns the
 * keys and tells the menu which entry is active.
 */
export function ComposerCommandMenu({ agentName, entries, query, activeKey, listId, skills, onActivate, onChoose }: {
  agentName: string;
  entries: ComposerMenuEntry[];
  query: string;
  activeKey?: string;
  listId: string;
  /** Present while this conversation's skills are being read or failed to read. */
  skills?: { loading: boolean; error?: string; refresh: () => void };
  onActivate: (key: string) => void;
  onChoose: (entry: ComposerMenuEntry) => void;
}) {
  const copy = useUiText().commandMenu;
  const activeIndex = Math.max(0, entries.findIndex((entry) => entry.key === activeKey));
  const active = entries[activeIndex];
  useEffect(() => {
    if (!active) return;
    document.getElementById(composerMenuOptionId(listId, activeIndex))?.scrollIntoView?.({ block: "nearest" });
  }, [active, activeIndex, listId]);
  const groups = (["commands", "skills"] as const)
    .map((group) => ({ group, items: entries.map((entry, index) => ({ entry, index })).filter(({ entry }) => entry.group === group) }))
    .filter(({ items, group }) => items.length > 0 || (group === "skills" && skills));
  return (
    <div className="command-menu" onMouseDown={(event) => event.preventDefault()}>
      <div aria-label={copy.title} className="command-menu-list" id={listId} role="listbox">
        {groups.map(({ group, items }) => (
          <div aria-labelledby={`${listId}-${group}`} className="command-menu-group" key={group} role="group">
            <div className="command-menu-group-label" id={`${listId}-${group}`}>
              <span>{copy[group]}</span>
              {items.length > 0 && <small>{items.length}</small>}
            </div>
            {items.map(({ entry, index }) => {
              const alias = matchedAlias(entry, query);
              return (
                <div
                  aria-disabled={entry.unavailable ? true : undefined}
                  aria-selected={index === activeIndex}
                  className={`command-menu-row${index === activeIndex ? " is-active" : ""}${entry.unavailable ? " is-unavailable" : ""}`}
                  id={composerMenuOptionId(listId, index)}
                  key={entry.key}
                  onClick={() => onChoose(entry)}
                  onMouseMove={() => { if (entry.key !== active?.key) onActivate(entry.key); }}
                  role="option"
                >
                  <span className="command-menu-name"><strong>/{entry.name}</strong>{alias && <small>/{alias}</small>}</span>
                  <span className="command-menu-summary">{entrySummary(entry.description)}</span>
                  {entry.unavailable && <span className="command-menu-state"><Icon name="warning" size={12} /></span>}
                </div>
              );
            })}
            {group === "skills" && skills && (skills.error
              ? <div className="command-menu-note" role="status">{copy.skillsFailed} <button onClick={skills.refresh} type="button">{copy.retry}</button></div>
              : skills.loading && <div className="command-menu-note" role="status">{copy.loadingSkills}</div>)}
          </div>
        ))}
        {entries.length === 0 && !skills?.loading && <p className="command-menu-empty">{copy.noMatch}</p>}
      </div>
      {active && <CommandDetail agentName={agentName} entry={active} />}
      <MenuKeys hints={[[["↑", "↓"], copy.keys.move], [["Enter"], copy.keys.run], [["Tab"], copy.keys.complete], [["Esc"], copy.keys.close]]} />
    </div>
  );
}

/** A composer menu's keys, each with what it does there. */
export function MenuKeys({ hints }: { hints: Array<[keys: string[], does: string]> }) {
  return (
    <div aria-hidden="true" className="command-menu-keys">
      {hints.map(([keys, does]) => <span key={keys.join()}>{keys.map((key) => <kbd key={key}>{key}</kbd>)} {does}</span>)}
    </div>
  );
}

function CommandDetail({ agentName, entry }: { agentName: string; entry: ComposerMenuEntry }) {
  const copy = useUiText().commandMenu;
  const oneTurn = useUiText().oneTurnModel;
  const route = entry.origin === "synchord" ? copy.routes.synchord
    : entry.skill ? (entry.group === "skills" ? copy.routes.skill : copy.routes.command(agentName))
      : entry.command?.action.type === "set_config_option" ? copy.routes.config
        : entry.command?.action.type === "compact_session" ? copy.routes.compact(agentName)
          : entry.command?.action.type === "fork_session" ? copy.routes.fork(agentName)
          : entry.command?.action.type === "manage_goal" ? copy.routes.goal(agentName)
          : entry.command?.action.type === "rewind_files" ? copy.routes.rewind(agentName)
          : entry.command?.action.type === "manage_memories" ? copy.routes.memories(agentName)
          : entry.command?.action.type === "manage_permissions" ? copy.routes.permissions(agentName)
          : entry.command?.action.type === "manage_memory_files" ? copy.routes.memoryFiles(agentName)
          : entry.command?.action.type === "add_directory" ? copy.routes.addDirectory(agentName)
          : entry.command?.action.type === "show_subagents" ? copy.routes.subagents(agentName)
          : entry.command?.action.type === "open_side_conversation" ? copy.routes.side(agentName)
          : entry.command?.action.type === "prompt" ? copy.routes.command(agentName)
            : copy.routes.query(agentName);
  return (
    <div aria-live="polite" className="command-menu-detail">
      <div className="command-menu-usage">
        <code>/{entry.name}{entry.inputHint ? ` ${entry.inputHint}` : ""}</code>
        {!entry.unavailable && <span>{route}</span>}
      </div>
      {entry.unavailable
        ? <p className="command-menu-unavailable">{entry.unavailable}</p>
        : entry.description && entry.description !== entrySummary(entry.description) && <p>{entry.description}</p>}
      {/* `/model <model> <message>`: one message on another model, and what it costs. */}
      {!entry.unavailable && entry.command?.action.type === "set_config_option" && entry.command.action.config_id === "model"
        && <p className="command-menu-one-turn"><code>/{entry.name} {oneTurn.usage}</code> {oneTurn.says}</p>}
      {(entry.aliases.length > 0 || entry.source) && <p className="command-menu-meta">
        {entry.aliases.length > 0 && <span>{copy.aliases} {entry.aliases.map((alias) => `/${alias}`).join(" ")}</span>}
        {entry.source && <span>{copy.source} {entry.source}</span>}
      </p>}
    </div>
  );
}
