/**
 * A shell command line in colour, as Claude Code's desktop shows one: each command's name, its
 * flags, quoted strings, variables, the operators between commands and a
 * comment, in the syntax colours code blocks use (`.cmd-*` in workbench.css).
 * highlight.js's bash grammar colours neither a command's name nor its flags,
 * so the line is read here; a here-document's body stays plain, as it is
 * another language's text.
 *
 * The tokens are shared: the desktop draws them as HTML (`highlightCommand`),
 * the Android app as nested Text in its own colours.
 */
const MAX_COMMAND_CHARS = 20_000;

/** Words after which the next word is still a command (`sudo git …`). */
const WRAPPERS = new Set(["sudo", "env", "time", "nohup", "exec", "command", "builtin", "xargs", "nice"]);
/** Words whose next argument is a value, then a command (`timeout 900 cargo …`). */
const WRAPPERS_WITH_VALUE = new Set(["timeout"]);
/** Operators after which a new command begins. */
const SEPARATORS = new Set(["&&", "||", ";;", "|", ";", "&", "("]);

export type CommandTokenKind = "name" | "flag" | "string" | "var" | "number" | "op" | "comment" | "heredoc";
export interface CommandToken { kind?: CommandTokenKind; text: string }

const escapeHtml = (text: string) => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** The command as escaped HTML whose only markup is `<span class="cmd-…">`. */
export function highlightCommand(command: string): string {
  return commandTokens(command).map((token) => token.kind ? `<span class="cmd-${token.kind}">${escapeHtml(token.text)}</span>` : escapeHtml(token.text)).join("");
}

/** The command cut into what each part is, in order; joined, the tokens are the command. */
export function commandTokens(command: string): CommandToken[] {
  if (command.length > MAX_COMMAND_CHARS) return [{ text: command }];
  const tokens: CommandToken[] = [];
  const push = (token: CommandToken) => {
    if (!token.text) return;
    const last = tokens.at(-1);
    if (last && last.kind === token.kind) last.text += token.text;
    else tokens.push({ ...token });
  };
  let index = 0;
  // Whether the next word names a command, and whether a value comes first.
  let commandNext = true;
  let valueNext = false;
  const heredocs: string[] = [];
  while (index < command.length) {
    const rest = command.slice(index);
    const char = command[index];
    if (char === "\n") {
      push({ text: "\n" });
      index += 1;
      // A here-document's body runs to the line that is its delimiter alone.
      while (heredocs.length > 0) {
        const delimiter = heredocs.shift()!;
        let line = index;
        let closed = false;
        while (line <= command.length) {
          const lineEnd = command.indexOf("\n", line);
          const stop = lineEnd < 0 ? command.length : lineEnd;
          if (command.slice(line, stop).trim() === delimiter) {
            push({ text: command.slice(index, line) });
            push({ kind: "heredoc", text: command.slice(line, stop) });
            index = stop;
            closed = true;
            break;
          }
          if (lineEnd < 0) break;
          line = lineEnd + 1;
        }
        if (!closed) {
          push({ text: command.slice(index) });
          return tokens;
        }
      }
      commandNext = true;
      valueNext = false;
      continue;
    }
    const space = rest.match(/^[^\S\n]+/);
    if (space) {
      push({ text: space[0] });
      index += space[0].length;
      continue;
    }
    if (char === "#" && (index === 0 || /\s/.test(command[index - 1]))) {
      const end = command.indexOf("\n", index);
      const text = command.slice(index, end < 0 ? command.length : end);
      push({ kind: "comment", text });
      index += text.length;
      continue;
    }
    const heredoc = rest.match(/^<<-?\s*(['"]?)([A-Za-z_][\w-]*)\1/);
    if (heredoc) {
      heredocs.push(heredoc[2]);
      push({ kind: "heredoc", text: heredoc[0] });
      index += heredoc[0].length;
      continue;
    }
    const operator = rest.match(/^(&&|\|\||;;|[0-9]?>>|[0-9]?>&[0-9]|&>|[0-9]?>|<<<|<|\||;|&|\(|\))/);
    if (operator) {
      push({ kind: "op", text: operator[0] });
      index += operator[0].length;
      if (SEPARATORS.has(operator[0])) {
        commandNext = true;
        valueNext = false;
      }
      continue;
    }
    // A word: quoted parts, variables and plain characters, up to a space or an operator.
    let word = "";
    const parts: CommandToken[] = [];
    let quoted = false;
    let substitution = false;
    while (index < command.length && !/[\s;&|()<>]/.test(command[index])) {
      const part = command.slice(index);
      const quote = part.match(/^'[^']*'?|^"(?:\\.|[^"\\])*"?/);
      if (quote) {
        parts.push({ kind: "string", text: quote[0] });
        word += quote[0];
        index += quote[0].length;
        quoted = true;
        continue;
      }
      const variable = part.match(/^\$(\{[^}]*\}?|\(\(?|[A-Za-z_]\w*|[0-9?#@*!$-])/);
      if (variable) {
        parts.push({ kind: "var", text: variable[0] });
        word += variable[0];
        index += variable[0].length;
        // `$(` opens a command of its own.
        if (variable[0].startsWith("$(")) {
          substitution = true;
          break;
        }
        continue;
      }
      const plain = part.match(/^(?:\\.|[^\s;&|()<>'"$\\])+|^[\\$]/)![0];
      parts.push({ text: plain });
      word += plain;
      index += plain.length;
    }
    if (word === "") continue;
    const equals = word.indexOf("=");
    const asParts = () => parts.forEach(push);
    // The part before `=` of an assignment or a flag, coloured as a name; the value as it was read.
    const named = (prefix: string) => {
      push({ kind: "flag", text: prefix });
      let skip = prefix.length;
      for (const part of parts) {
        if (skip >= part.text.length) { skip -= part.text.length; continue; }
        push({ kind: part.kind, text: part.text.slice(skip) });
        skip = 0;
      }
    };
    if (substitution) {
      asParts();
      commandNext = true;
      valueNext = false;
    } else if (commandNext && /^[A-Za-z_]\w*=/.test(word)) {
      named(word.slice(0, equals + 1));
    } else if (valueNext) {
      if (word.startsWith("-")) push({ kind: "flag", text: word });
      else {
        if (/^\d+(\.\d+)?[smhd]?$/.test(word)) push({ kind: "number", text: word });
        else asParts();
        valueNext = false;
      }
    } else if (commandNext && !quoted) {
      push({ kind: "name", text: word });
      commandNext = WRAPPERS.has(word) || WRAPPERS_WITH_VALUE.has(word);
      valueNext = WRAPPERS_WITH_VALUE.has(word);
    } else if (/^--?[A-Za-z0-9]/.test(word)) {
      const prefix = word.slice(0, equals + 1);
      if (equals > 0 && !/['"]/.test(prefix)) named(prefix);
      else if (quoted) asParts();
      else push({ kind: "flag", text: word });
      commandNext = false;
    } else {
      asParts();
      commandNext = false;
    }
  }
  return tokens;
}
