import { useEffect, useMemo, useRef } from "react";

import { highlightLines, languageForPath } from "./highlight";

export function FileContent({
  content,
  line,
  path,
  startLine,
}: {
  content: string;
  line?: number;
  /** The file's path, to choose a highlighting language from its name. */
  path?: string;
  startLine?: number;
}) {
  const targetRef = useRef<HTMLSpanElement>(null);
  const lines = content.split("\n");
  const targetAbsolute = line ?? -1;
  // Highlighted as a whole file so comments and strings that cross lines keep
  // their colour, then split back into lines that each keep a number.
  const highlighted = useMemo(
    () => (path ? highlightLines(content, languageForPath(path)) : undefined),
    [content, path],
  );

  useEffect(() => {
    targetRef.current?.scrollIntoView({ block: "center" });
  }, [content, targetAbsolute, startLine]);

  return (
    <pre className={highlighted ? "file-content file-content-gutter hljs" : "file-content file-content-gutter"}>
      <code>
        {lines.map((text, index) => {
          const number = (startLine ?? 1) + index;
          const isTarget = startLine !== undefined && number === targetAbsolute;
          const html = highlighted?.[index];
          return (
            <span className={isTarget ? "file-line file-target-line" : "file-line"} key={index} ref={isTarget ? targetRef : undefined}>
              {startLine !== undefined && <span className="file-line-number" aria-hidden="true">{number}</span>}
              {html
                ? <span className="file-line-text" dangerouslySetInnerHTML={{ __html: html }} />
                : <span className="file-line-text">{text || " "}</span>}
            </span>
          );
        })}
      </code>
    </pre>
  );
}
