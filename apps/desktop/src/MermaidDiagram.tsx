import { useEffect, useId, useState } from "react";

import { useUiText } from "./locale";

export function MermaidDiagram({ source }: { source: string }) {
  const rawId = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const text = useUiText().workspaceBrowser;
  const [svg, setSvg] = useState<string>();
  const [error, setError] = useState<string>();

  useEffect(() => {
    let cancelled = false;
    setSvg(undefined);
    setError(undefined);
    void (async () => {
      try {
        const mermaid = (await import("mermaid")).default;
        mermaid.initialize({
          startOnLoad: false,
          securityLevel: "strict",
          theme: document.documentElement.dataset.theme === "light" ? "neutral" : "dark",
        });
        const { svg: rendered } = await mermaid.render(`mermaid-${rawId}`, source);
        if (!cancelled) setSvg(rendered);
      } catch (cause) {
        if (!cancelled) setError(cause instanceof Error ? cause.message : String(cause));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [rawId, source]);

  if (error) {
    return (
      <div className="mermaid-preview mermaid-error">
        <div className="file-warning">{text.diagramFailed}</div>
        <pre className="file-content"><code>{source}</code></pre>
      </div>
    );
  }
  if (!svg) {
    return (
      <div className="mermaid-preview mermaid-pending">
        <span>{text.renderingDiagram}</span>
        <pre className="file-content"><code>{source}</code></pre>
      </div>
    );
  }
  return <div className="mermaid-preview" dangerouslySetInnerHTML={{ __html: svg }} />;
}
