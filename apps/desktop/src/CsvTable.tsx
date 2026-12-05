import { useUiText } from "./locale";
import { parseDelimitedTable } from "./workspacePreview";

export function CsvTable({ content, path }: { content: string; path: string }) {
  const text = useUiText().workspaceBrowser;
  const table = parseDelimitedTable(content, path);
  if (table.headers.length === 0 && table.rows.length === 0) {
    return <div className="file-state">{text.tableEmpty}</div>;
  }
  return (
    <div className="csv-table-wrap">
      {table.truncated && <div className="file-warning">{text.tableTruncated}</div>}
      <table className="csv-table">
        {table.headers.length > 0 && (
          <thead>
            <tr>
              {table.headers.map((header, index) => (
                <th key={`${index}:${header}`}>{header || `Column ${index + 1}`}</th>
              ))}
            </tr>
          </thead>
        )}
        <tbody>
          {table.rows.map((row, rowIndex) => (
            <tr key={rowIndex}>
              {(row.length >= table.headers.length ? row : [...row, ...Array(Math.max(0, table.headers.length - row.length)).fill("")]).slice(0, Math.max(table.headers.length, row.length)).map((cell, cellIndex) => (
                <td key={`${rowIndex}:${cellIndex}`}>{cell}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
