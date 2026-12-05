import { useState } from "react";

import { jsonPreviewTruncated, maxJsonPreviewNodes } from "./workspacePreview";

export function JsonTree({ value }: { value: unknown }) {
  const truncated = jsonPreviewTruncated(value);
  return (
    <div className="json-tree">
      {truncated && (
        <div className="file-warning">JSON tree stopped after {maxJsonPreviewNodes} nodes.</div>
      )}
      <JsonNode depth={0} name="$" remaining={maxJsonPreviewNodes} value={value} />
    </div>
  );
}

function JsonNode({
  depth,
  name,
  remaining,
  value,
}: {
  depth: number;
  name: string;
  remaining: number;
  value: unknown;
}) {
  const [open, setOpen] = useState(depth < 2);
  if (remaining <= 0) return <div className="json-node json-ellipsis">…</div>;
  if (value === null || typeof value !== "object") {
    return (
      <div className="json-node">
        <span className="json-key">{name}</span>
        <span className={`json-value json-${value === null ? "null" : typeof value}`}>{formatLeaf(value)}</span>
      </div>
    );
  }
  const entries = Array.isArray(value)
    ? value.map((entry, index) => [String(index), entry] as const)
    : Object.entries(value as Record<string, unknown>);
  const label = Array.isArray(value) ? `Array(${value.length})` : `Object(${entries.length})`;
  return (
    <div className="json-node json-collection">
      <button aria-expanded={open} className="json-toggle" onClick={() => setOpen((current) => !current)} type="button">
        {open ? "▾" : "▸"} <span className="json-key">{name}</span> <span className="json-meta">{label}</span>
      </button>
      {open && (
        <div className="json-children">
          {entries.map(([key, entry], index) => (
            <JsonNode
              depth={depth + 1}
              key={`${name}.${key}`}
              name={key}
              remaining={remaining - 1 - index}
              value={entry}
            />
          ))}
        </div>
      )}
    </div>
  );
}

function formatLeaf(value: unknown): string {
  if (typeof value === "string") return JSON.stringify(value);
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return "null";
}
