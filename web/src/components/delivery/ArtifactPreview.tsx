// A read-only viewer for one delivered file.
//
// This is the acceptance half of the handoff pane: before it, the operator could
// see that a file was presented and ask the workbench to open it, but could not
// read a paragraph, check a JSON field, or scan a table without leaving the
// session. The viewer renders text locally and never writes.
//
// Formats are decided by extension, not by trusting the bytes to be valid:
// broken JSON is shown as text with a sentence saying it did not parse, and a
// binary or truncated file keeps the "open in workbench" route rather than
// pretending the preview is the whole file.
import { useEffect, useMemo, useState } from 'react';
import type { FileText } from '../../api/workspace/workbench';
import { t as ui } from '../../i18n';
import { Markdown } from '../ui/Markdown';
import './artifact-preview.css';

export interface ArtifactPreviewProps {
  path: string;
  loadFile: (path: string) => Promise<FileText>;
  onOpenInWorkbench?: (path: string) => void;
}

type Kind = 'markdown' | 'json' | 'csv' | 'tsv' | 'html' | 'text';

function extensionOf(path: string): string {
  const name = path.replace(/\\/g, '/').split('/').pop() ?? '';
  const dot = name.lastIndexOf('.');
  return dot < 0 ? '' : name.slice(dot + 1).toLowerCase();
}

function kindOf(path: string): Kind {
  const extension = extensionOf(path);
  if (extension === 'md' || extension === 'markdown' || extension === 'mdx') return 'markdown';
  if (extension === 'json' || extension === 'jsonl' || extension === 'ndjson') return 'json';
  if (extension === 'csv') return 'csv';
  if (extension === 'tsv' || extension === 'tab') return 'tsv';
  if (extension === 'html' || extension === 'htm') return 'html';
  return 'text';
}

/** RFC-4180-ish rows, bounded so a 10 MB single line cannot lock the frame. */
export function parseDelimited(text: string, delimiter: string, maxRows = 400, maxColumns = 40): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = '';
  let quoted = false;
  for (let index = 0; index < text.length; index += 1) {
    const character = text[index] ?? '';
    if (quoted) {
      if (character === '"') {
        if (text[index + 1] === '"') {
          field += '"';
          index += 1;
        } else {
          quoted = false;
        }
      } else {
        field += character;
      }
    } else if (character === '"') {
      quoted = true;
    } else if (character === delimiter) {
      if (row.length < maxColumns) row.push(field);
      field = '';
    } else if (character === '\n' || character === '\r') {
      if (character === '\r' && text[index + 1] === '\n') index += 1;
      if (row.length < maxColumns) row.push(field);
      rows.push(row);
      row = [];
      field = '';
      if (rows.length >= maxRows) return rows;
    } else {
      field += character;
    }
  }
  if (field !== '' || row.length > 0) {
    if (row.length < maxColumns) row.push(field);
    rows.push(row);
  }
  return rows;
}

function Table({ rows }: { rows: string[][] }) {
  if (rows.length === 0) return <p className="muted">{ui('表格是空的。')}</p>;
  const head = rows[0] ?? [];
  const body = rows.slice(1);
  return (
    <div className="artifact-table-wrap">
      <table className="artifact-table">
        <thead>
          <tr>{head.map((cell, index) => <th key={String(index)}>{cell}</th>)}</tr>
        </thead>
        <tbody>
          {body.map((row, rowIndex) => (
            <tr key={String(rowIndex)}>
              {head.map((_, cellIndex) => <td key={String(cellIndex)}>{row[cellIndex] ?? ''}</td>)}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function ArtifactPreview({ path, loadFile, onOpenInWorkbench }: ArtifactPreviewProps) {
  const [file, setFile] = useState<FileText | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reading, setReading] = useState(true);
  const kind = kindOf(path);

  useEffect(() => {
    let live = true;
    setReading(true);
    setError(null);
    setFile(null);
    loadFile(path).then(
      (next) => {
        if (!live) return;
        setFile(next);
        setReading(false);
      },
      (cause: unknown) => {
        if (!live) return;
        setError(cause instanceof Error ? cause.message : String(cause));
        setReading(false);
      },
    );
    return () => {
      live = false;
    };
  }, [path, loadFile]);

  const json = useMemo(() => {
    if (file === null || kind !== 'json' || file.binary) return null;
    try {
      return { text: JSON.stringify(JSON.parse(file.text) as unknown, null, 2), error: null as string | null };
    } catch (cause) {
      return { text: file.text, error: cause instanceof Error ? cause.message : String(cause) };
    }
  }, [file, kind]);

  const rows = useMemo(() => {
    if (file === null || file.binary || (kind !== 'csv' && kind !== 'tsv')) return [];
    return parseDelimited(file.text, kind === 'tsv' ? '\t' : ',');
  }, [file, kind]);

  return (
    <section className="artifact-preview" aria-label={ui('交付预览')} data-artifact-preview>
      <header className="artifact-head">
        <span className="artifact-path mono" title={path}>{path}</span>
        {onOpenInWorkbench === undefined ? null : (
          <button
            type="button"
            className="button button-ghost artifact-open"
            onClick={() => onOpenInWorkbench(path)}
          >
            {ui('在工作台打开')}
          </button>
        )}
      </header>

      {reading && <p className="muted artifact-note">{ui('正在读取文件…')}</p>}
      {error !== null && <p className="banner banner-error artifact-error" role="alert">{ui('读取失败：')}{error}</p>}

      {file !== null && !file.binary && (
        <>
          {file.truncated && <p className="banner banner-warn artifact-note">{ui('只显示前 1 MiB；完整内容请在工作台打开。')}</p>}
          {kind === 'markdown' && <div className="artifact-markdown"><Markdown text={file.text} /></div>}
          {kind === 'json' && (
            <>
              {json?.error !== null && json?.error !== undefined && (
                <p className="artifact-note artifact-parse-error">{ui('JSON 解析失败，按原文显示：')}{json.error}</p>
              )}
              <pre className="artifact-pre">{json?.text ?? file.text}</pre>
            </>
          )}
          {(kind === 'csv' || kind === 'tsv') && <Table rows={rows} />}
          {kind === 'html' && (
            <>
              <p className="artifact-note">{ui('HTML 预览在空沙箱里渲染：脚本不会运行，表单不会提交。')}</p>
              <iframe
                className="artifact-html"
                title={ui('HTML 预览')}
                sandbox=""
                srcDoc={file.text}
              />
            </>
          )}
          {kind === 'text' && <pre className="artifact-pre">{file.text}</pre>}
        </>
      )}

      {file !== null && file.binary && (
        <p className="artifact-note">{ui('这是二进制文件，不能在这里按文本预览。')}</p>
      )}
    </section>
  );
}
