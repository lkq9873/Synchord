import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import c from "highlight.js/lib/languages/c";
import cpp from "highlight.js/lib/languages/cpp";
import css from "highlight.js/lib/languages/css";
import dockerfile from "highlight.js/lib/languages/dockerfile";
import go from "highlight.js/lib/languages/go";
import ini from "highlight.js/lib/languages/ini";
import java from "highlight.js/lib/languages/java";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import markdown from "highlight.js/lib/languages/markdown";
import powershell from "highlight.js/lib/languages/powershell";
import python from "highlight.js/lib/languages/python";
import rust from "highlight.js/lib/languages/rust";
import shell from "highlight.js/lib/languages/shell";
import sql from "highlight.js/lib/languages/sql";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";

/**
 * Syntax highlighting for code the workbench shows: fenced blocks in messages,
 * file previews and diffs.
 *
 * A curated set of languages keeps the bundle small; each brings its own
 * aliases (`ts`, `tsx`, `rs`, `py`, `sh`, `yml`, `toml`, `html`...), so a fence
 * label or a file extension usually names one directly. Anything unknown, or
 * too large to highlight without stalling a render, stays plain text.
 *
 * highlight.js escapes the source before wrapping tokens in `<span>`s, so the
 * HTML it returns contains no markup from the code itself.
 */
const LANGUAGES = {
  bash, c, cpp, css, dockerfile, go, ini, java, javascript, json, markdown,
  powershell, python, rust, shell, sql, typescript, xml, yaml,
};
for (const [name, language] of Object.entries(LANGUAGES)) hljs.registerLanguage(name, language);

const MAX_HIGHLIGHT_CHARS = 200_000;
const MAX_HIGHLIGHT_LINES = 5_000;

export function isHighlightable(language: string | undefined): language is string {
  return Boolean(language && hljs.getLanguage(language));
}

/** Highlighted HTML for `code`, or undefined when it should stay plain. */
export function highlightCode(code: string, language: string | undefined): string | undefined {
  if (!isHighlightable(language) || code.length > MAX_HIGHLIGHT_CHARS) return undefined;
  try {
    return hljs.highlight(code, { language, ignoreIllegals: true }).value;
  } catch {
    return undefined;
  }
}

/**
 * The same highlighting split into one HTML string per source line, with every
 * line's open spans closed at its end and reopened on the next -- so a comment
 * or string that crosses lines keeps its colour and each line stays a valid
 * fragment that can carry its own number and target highlight.
 */
export function highlightLines(code: string, language: string | undefined): string[] | undefined {
  if (code.split("\n").length > MAX_HIGHLIGHT_LINES) return undefined;
  const html = highlightCode(code, language);
  if (html === undefined) return undefined;
  const lines: string[] = [];
  const open: string[] = [];
  let current = "";
  for (const token of html.split(/(<span[^>]*>|<\/span>|\n)/)) {
    if (token === "\n") {
      lines.push(current + "</span>".repeat(open.length));
      current = open.join("");
    } else if (token.startsWith("<span")) {
      open.push(token);
      current += token;
    } else if (token === "</span>") {
      open.pop();
      current += token;
    } else {
      current += token;
    }
  }
  lines.push(current + "</span>".repeat(open.length));
  return lines;
}

/** The highlighting language for a file, from its name. */
export function languageForPath(path: string): string | undefined {
  const name = path.split(/[\\/]/).pop()?.toLowerCase() ?? "";
  if (name === "dockerfile" || name.startsWith("dockerfile.")) return "dockerfile";
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return undefined;
  const extension = name.slice(dot + 1);
  return isHighlightable(extension) ? extension : undefined;
}
