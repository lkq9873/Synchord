import { Children, cloneElement, isValidElement, lazy, memo, Suspense, useContext, useMemo, type ComponentProps, type MouseEvent, type ReactElement, type ReactNode } from "react";
import ReactMarkdown, { defaultUrlTransform, type Components } from "react-markdown";
import remarkGfm from "remark-gfm";

import { DiffContent } from "./DiffContent";
import { highlightCode } from "./highlight";
import { HydraBlock } from "./HydraBlock";
import { LinkOpener } from "./linkOpener";
import { MATH_ELEMENT, maskMath } from "./mathSource";
import { ALERT_KINDS, remarkAlerts, type AlertKind } from "./markdownAlerts";
import { useUiText } from "./locale";
import { MermaidDiagram } from "./MermaidDiagram";
import {
  decodeWorkspaceReference,
  encodeWorkspaceReference,
  findWorkspaceReferences,
  parseWorkspaceReference,
  type WorkspaceReference,
} from "./workspaceReferences";

const MathFormula = lazy(() => import("./MathFormula"));

interface MarkdownNode {
  children?: MarkdownNode[];
  type: string;
  url?: string;
  value?: string;
}

function createWorkspaceReferencePlugin(workspacePath: string) {
  return () => (tree: MarkdownNode) => {
    function visit(node: MarkdownNode) {
      if (!node.children || node.type === "link" || node.type === "linkReference") return;
      const nextChildren: MarkdownNode[] = [];
      for (const child of node.children) {
        if (child.type !== "text" || !child.value) {
          visit(child);
          nextChildren.push(child);
          continue;
        }
        const matches = findWorkspaceReferences(child.value, workspacePath);
        if (matches.length === 0) {
          nextChildren.push(child);
          continue;
        }
        let cursor = 0;
        for (const match of matches) {
          if (match.start > cursor) nextChildren.push({ type: "text", value: child.value.slice(cursor, match.start) });
          nextChildren.push({
            type: "link",
            url: encodeWorkspaceReference(match),
            children: [{ type: "text", value: match.text }],
          });
          cursor = match.end;
        }
        if (cursor < child.value.length) nextChildren.push({ type: "text", value: child.value.slice(cursor) });
      }
      node.children = nextChildren;
    }
    visit(tree);
  };
}

function languageName(className?: string): string | undefined {
  return className?.match(/(?:^|\s)language-([^\s]+)/)?.[1];
}

function RichPre({ children, ...props }: ComponentProps<"pre">) {
  const onlyChild = Children.count(children) === 1 ? Children.only(children) : undefined;
  if (isValidElement<{ children?: ReactNode; className?: string }>(onlyChild)) {
    const language = languageName(onlyChild.props.className);
    const content = String(onlyChild.props.children ?? "").replace(/\n$/, "");
    if (language === "diff" || language === "patch") {
      return <div className="rich-code-block rich-diff-block"><div className="rich-code-label">{language}</div><DiffContent compact patch={content} /></div>;
    }
    if (language === "mermaid") {
      return <div className="rich-code-block rich-mermaid-block"><div className="rich-code-label">mermaid</div><MermaidDiagram source={content} /></div>;
    }
    const blockClassName = [onlyChild.props.className, "rich-block-code-content"].filter(Boolean).join(" ");
    // highlight.js escapes the source before adding its spans, so this HTML
    // carries no markup from the message itself.
    const highlighted = highlightCode(content, language);
    const plain = (
      <div className="rich-code-block">
        {language && <div className="rich-code-label">{language}</div>}
        <pre {...props}>{highlighted !== undefined
          ? <code className={`${blockClassName} hljs`} dangerouslySetInnerHTML={{ __html: highlighted }} />
          : cloneElement(onlyChild as ReactElement<{ children?: ReactNode; className?: string }>, { className: blockClassName }, content)}</pre>
      </div>
    );
    // A lead's parts for its members, each with the member that took it.
    return language === "hydra" ? <HydraBlock fallback={plain} source={content} /> : plain;
  }
  return <pre {...props}>{children}</pre>;
}

/**
 * Memoised, because it re-parses its whole `children` on every render.
 *
 * `App.tsx` re-renders on every streamed chunk, and every turn in the
 * conversation renders one of these. Without this, one chunk re-parsed the
 * Markdown of every message in the session and re-scanned all of it for
 * workspace references -- work that grows with the conversation and is paid per
 * chunk. Only the turn whose text actually changed needs to re-render.
 *
 * This only holds while `onOpenReference` is stable; `App.tsx` passes a
 * `useCallback`, and `crossCuttingGuards` asserts it still does.
 */
/** Elements a passage of an answer is chosen by: each block of the drawn Markdown. */
const SOURCE_BLOCKS = new Set(["p", "li", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "pre", "td", "th"]);
interface SourceNode { type?: string; tagName?: string; position?: { start?: { offset?: number }; end?: { offset?: number } }; properties?: Record<string, unknown>; children?: SourceNode[] }

/**
 * A rehype step that writes each block's place in the Markdown it came from
 * on it (`data-src-start`, `data-src-end`, the source's UTF-16 offsets): a
 * passage chosen in the drawn answer goes back to the source through them
 * (answerSelection.ts).
 */
function markSourcePositions() {
  const walk = (node: SourceNode) => {
    const start = node.position?.start?.offset, end = node.position?.end?.offset;
    if (node.type === "element" && node.tagName && SOURCE_BLOCKS.has(node.tagName) && start !== undefined && end !== undefined) {
      node.properties = { ...node.properties, dataSrcStart: start, dataSrcEnd: end };
    }
    for (const child of node.children ?? []) walk(child);
  };
  return (tree: SourceNode) => { walk(tree); };
}

/** A quote, or a GitHub alert drawn with its kind's name (markdownAlerts.ts). */
function AlertQuote({ children, node: _node, ...props }: ComponentProps<"blockquote"> & { node?: unknown }) {
  const names = useUiText().timeline.alerts;
  const raw = (props as Record<string, unknown>)["data-alert"];
  const kind = typeof raw === "string" && (ALERT_KINDS as readonly string[]).includes(raw) ? raw as AlertKind : undefined;
  return <blockquote {...props}>{kind && <span className="markdown-alert-label">{names[kind]}</span>}{children}</blockquote>;
}

/**
 * A link on the web, followed where the person chose (linkOpener.ts). A
 * click with a key held, or not with the main button, is the person's own
 * browser's, as before.
 */
function WebLink({ href, children, ...props }: ComponentProps<"a"> & { href: string }) {
  const open = useContext(LinkOpener);
  const follow = (event: MouseEvent<HTMLAnchorElement>) => {
    if (event.button !== 0 || event.ctrlKey || event.shiftKey || event.metaKey || event.altKey) return;
    if (open?.(href)) event.preventDefault();
  };
  return <a {...props} href={href} onClick={follow} rel="noreferrer" target="_blank">{children}</a>;
}

/** A formula of the answer (mathSource.ts), as it was written until KaTeX has loaded. */
function RichMath({ tex = "", mode }: { tex?: string; mode?: string }) {
  return <Suspense fallback={<code>{tex}</code>}><MathFormula display={mode === "display"} tex={tex} /></Suspense>;
}

function RichMessageView({ children, onOpenReference, workspacePath, sourcePositions = false }: {
  children: string;
  onOpenReference: (reference: WorkspaceReference) => void;
  workspacePath: string;
  /** Mark each block with its source offsets, for feedback on a passage. */
  sourcePositions?: boolean;
}) {
  const workspacePlugin = useMemo(() => createWorkspaceReferencePlugin(workspacePath), [workspacePath]);
  const math = useMemo(() => maskMath(children), [children]);
  const components = useMemo<Components>(() => ({
    a({ children: linkChildren, href, ...props }) {
      const decodedReference = decodeWorkspaceReference(href);
      const encodedReference = decodedReference
        ? parseWorkspaceReference(`${decodedReference.path}${decodedReference.line ? `:${decodedReference.line}${decodedReference.column ? `:${decodedReference.column}` : ""}` : ""}`, workspacePath)
        : undefined;
      const directReference = encodedReference ?? parseWorkspaceReference(href ?? "", workspacePath);
      if (directReference) {
        return <button className="file-reference" onClick={() => onOpenReference(directReference)} title={`Open ${directReference.path}${directReference.line ? ` at line ${directReference.line}` : ""}`} type="button">{linkChildren}</button>;
      }
      // Only a page on the web is a link. A path outside the workspace (or
      // with a dot in a folder's name) is not a reference either; as a link
      // it did nothing on the desktop, and on the phone it took the page to
      // an address the computer has no page for, with no way back.
      if (!href || !/^(?:https?|mailto):/i.test(href)) return <span className="inert-link" title={href || undefined}>{linkChildren}</span>;
      return <WebLink {...props} href={href}>{linkChildren}</WebLink>;
    },
    code({ children: codeChildren, className, ...props }) {
      const rawValue = String(codeChildren);
      const value = rawValue.replace(/\n$/, "");
      const blockCode = rawValue.includes("\n");
      const reference = !className && !blockCode
        ? parseWorkspaceReference(value, workspacePath)
        : undefined;
      if (reference) {
        return <button className="file-reference inline-code" onClick={() => onOpenReference(reference)} title={`Open ${reference.path}${reference.line ? ` at line ${reference.line}` : ""}`} type="button">{value}</button>;
      }
      return <code {...props} className={className}>{codeChildren}</code>;
    },
    img({ alt, src, ...props }) {
      const label = alt?.trim() || "Remote image";
      if (src && /^data:image\/(?:png|jpeg|gif|webp);base64,/i.test(src)) {
        return <img {...props} alt={label} loading="lazy" referrerPolicy="no-referrer" src={src} />;
      }
      if (src && /^https:\/\//i.test(src)) {
        return <WebLink className="remote-image-link" href={src}>{label} · open image</WebLink>;
      }
      return <span className="remote-image-link">{label} · image omitted</span>;
    },
    pre: RichPre,
    blockquote: AlertQuote,
    ...({ [MATH_ELEMENT]: RichMath } as Components),
  }), [onOpenReference, workspacePath]);

  return (
    <div className="rich-message">
      <ReactMarkdown
        components={components}
        remarkPlugins={math.plugin ? [remarkGfm, remarkAlerts, math.plugin, workspacePlugin] : [remarkGfm, remarkAlerts, workspacePlugin]}
        rehypePlugins={sourcePositions ? [markSourcePositions] : undefined}
        urlTransform={(url) => url.startsWith("synchord-file:") ? url : defaultUrlTransform(url)}
      >
        {math.markdown}
      </ReactMarkdown>
    </div>
  );
}

export const RichMessage = memo(RichMessageView);
