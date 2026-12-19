import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { i18next } from "../i18n";
import { AttachmentTableGrid } from "./attachment-table-grid";
import { CSV_MAX_COLUMNS, CSV_RECORD_BYTES, type CsvIndex } from "./csv-byte-index";
import { detectCsvDelimiter } from "./csv-delimiter-detection";
import { parseCsv } from "./csv-parse";
import { CsvPagedPreview } from "./csv-paged-preview";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";

const { t } = i18next;
const PAGED_BYTES = 1024 * 1024;
const SNIFF_BYTES = 64 * 1024;
type Source = { size: number; read: (start: number, end: number) => Promise<Uint8Array<ArrayBuffer>> };
type Sort = { column: number; direction: "ascending" | "descending" };
type Opened = { source: Source; detected: string; text: string | null };

type Props = {
  openSource: (signal: AbortSignal) => Promise<Source>;
  filename: string;
  contentType?: string | null;
  loading: ReactNode;
  renderError: (error: string, retry: () => void) => ReactNode;
};

export function DelimitedFilePreview({
  openSource, filename, contentType, loading, renderError,
}: Props) {
  const [opened, setOpened] = useState<Opened>();
  const [error, setError] = useState<string>();
  const [attempt, setAttempt] = useState(0);
  const [choice, setChoice] = useState("auto");
  const delimiterItems = [
    { value: "auto", label: t("reader:attachmentViewer.delimiterAuto") },
    ...([ [",", "delimiterComma"], [";", "delimiterSemicolon"], ["\t", "delimiterTab"], ["|", "delimiterPipe"] ] as const).map(([value, label]) => ({ value, label: t(`reader:attachmentViewer.${label}`) })),
  ];
  const retry = () => setAttempt((value) => value + 1);

  useEffect(() => {
    const controller = new AbortController();
    setOpened(undefined);
    setError(undefined);
    void (async () => {
      const source = await openSource(controller.signal);
      const length = Math.min(source.size, source.size < PAGED_BYTES ? source.size : SNIFF_BYTES);
      const bytes = length ? await source.read(0, length) : new Uint8Array();
      // Streaming decode leaves a multibyte character split by the sniff boundary pending.
      const prefix = new TextDecoder("utf-8", { fatal: true }).decode(bytes, { stream: length < source.size });
      const detectionName = /^text\/tab-separated-values(?:;|$)/i.test(contentType ?? "") ? "attachment.tsv" : filename;
      const detected = detectCsvDelimiter(detectionName, prefix, { truncated: length < source.size });
      if (!controller.signal.aborted) {
        setOpened({ source, detected, text: length === source.size ? prefix : null });
      }
    })().catch((cause: unknown) => {
      if (!controller.signal.aborted) setError(String(cause));
    });
    return () => controller.abort();
  }, [openSource, filename, contentType, attempt]);

  if (error) return renderError(error, retry);
  if (!opened) return loading;
  const delimiter = choice === "auto" ? opened.detected : choice;
  const footer = (rows: number, columns: number) => (
    <div className="flex shrink-0 flex-wrap items-center gap-4 border-t border-border/60 px-3 py-1 text-xs text-muted-foreground">
      <span>{t("reader:attachmentViewer.tableShape", {
        rows: rows.toLocaleString(i18next.language),
        columns: columns.toLocaleString(i18next.language),
      })}</span>
      <label className="flex items-center gap-2">
        {t("reader:attachmentViewer.delimiter")}
        <Select items={delimiterItems} value={choice} onValueChange={(value) => setChoice(value ?? "")}>
          <SelectTrigger aria-label={t("reader:attachmentViewer.delimiter")} size="sm" className="text-xs">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {delimiterItems.map((item) => (
              <SelectItem key={item.value} value={item.value}>{item.label}</SelectItem>
            ))}
          </SelectContent>
        </Select>
      </label>
    </div>
  );
  return (
    <div className="attachment-viewer">
      {opened.text === null
        ? <PagedTable key={delimiter} source={opened.source} delimiter={delimiter} renderError={renderError} retry={retry} footer={footer} />
        : <SmallTable key={delimiter} text={opened.text} delimiter={delimiter} renderError={renderError} retry={retry} footer={footer} />}
    </div>
  );
}

type TableFooter = (rows: number, columns: number) => ReactNode;

function TableStatus({ children }: { children: ReactNode }) {
  return <div role="status" className="flex flex-1 items-center justify-center p-4 text-sm text-muted-foreground">{children}</div>;
}

function SmallTable({ text, delimiter, renderError, retry, footer }: {
  text: string; delimiter: string; renderError: Props["renderError"]; retry: () => void; footer: TableFooter;
}) {
  const [filter, setFilter] = useState("");
  const [sort, setSort] = useState<Sort | null>(null);
  const parsed = useMemo(() => {
    try {
      return { table: parseCsv(text, delimiter, {
        maxColumns: CSV_MAX_COLUMNS, maxRecordLength: CSV_RECORD_BYTES, maxCells: PAGED_BYTES,
      }) };
    } catch (cause) {
      return { error: String(cause) };
    }
  }, [text, delimiter]);
  const body = useMemo(() => {
    const query = filter.trim().toLocaleLowerCase();
    const rows = (parsed.table?.rows ?? []).slice(1).map((cells, index) => ({ cells, number: index + 1 }));
    const matching = query ? rows.filter(({ cells }) => cells.some((cell) => cell.toLocaleLowerCase().includes(query))) : rows;
    if (sort) {
      const collator = new Intl.Collator(i18next.language, { numeric: true, sensitivity: "base" });
      const sign = sort.direction === "ascending" ? 1 : -1;
      matching.sort((left, right) => sign * collator.compare(left.cells[sort.column] ?? "", right.cells[sort.column] ?? ""));
    }
    return matching;
  }, [parsed, filter, sort]);

  const sampleRows = useMemo(() => parsed.table?.rows.slice(1, 201) ?? [], [parsed]);
  if (!parsed.table) return renderError(parsed.error, retry);
  const { rows, maxColumns } = parsed.table;
  if (!rows.length) return <><TableStatus>{t("reader:attachmentViewer.emptyTable")}</TableStatus>{footer(0, 0)}</>;
  return (
    <>
      <div className="flex shrink-0 items-center gap-2 border-b border-border/60 px-3 py-1.5">
        <input
          type="search"
          className="h-7 min-w-0 rounded border border-input bg-background px-2 text-xs"
          aria-label={t("reader:attachmentViewer.filterRows")}
          placeholder={t("reader:attachmentViewer.filterRows")}
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
        />
      </div>
      {!body.length && filter.trim() && <TableStatus>{t("reader:attachmentViewer.noMatchingRows")}</TableStatus>}
      <AttachmentTableGrid
        header={rows[0]}
        sampleRows={sampleRows}
        columnCount={maxColumns}
        rowCount={body.length}
        getRow={(row) => body[row]?.cells}
        getRowNumber={(row) => body[row]?.number ?? row + 1}
        sort={sort}
        renderHeader={(label, column) => (
          <button
            type="button"
            className="block min-w-0 flex-1 truncate pr-1 text-left"
            onClick={() => setSort((previous) => ({
              column, direction: previous?.column === column && previous.direction === "ascending" ? "descending" : "ascending",
            }))}
          >{label}{sort?.column === column && (sort.direction === "ascending" ? " ↑" : " ↓")}</button>
        )}
      />
      {footer(body.length, maxColumns)}
    </>
  );
}

function PagedTable({ source, delimiter, renderError, retry, footer }: {
  source: Source; delimiter: string; renderError: Props["renderError"]; retry: () => void; footer: TableFooter;
}) {
  const [ready, setReady] = useState<{ preview: CsvPagedPreview; index: CsvIndex; header: string[]; sampleRows: string[][] }>();
  const [progress, setProgress] = useState(0);
  const [error, setError] = useState<string>();
  const [visible, setVisible] = useState<{ first: number; last: number }>();
  const [rows, setRows] = useState<Map<number, string[]>>();

  const showRows = useCallback((first: number, last: number) => {
    setVisible((previous) => previous?.first === first && previous.last === last ? previous : { first, last });
  }, []);

  useEffect(() => {
    let preview: CsvPagedPreview | undefined;
    let disposed = false;
    void (async () => {
      preview = new CsvPagedPreview(source);
      const index = await preview.buildIndex(delimiter, (bytes) => {
        if (!disposed) setProgress(Math.floor(bytes / source.size * 100));
      });
      const [header = [], ...sampleRows] = await preview.firstRows(index);
      if (!disposed) setReady({ preview, index, header, sampleRows });
    })().catch((cause: unknown) => {
      if (!disposed) setError(String(cause));
    });
    return () => {
      disposed = true;
      preview?.close();
    };
  }, [source, delimiter]);

  useEffect(() => {
    if (!ready || !visible) return;
    let stale = false;
    void ready.preview.rows(ready.index, visible.first, visible.last, () => stale)
      .then((loaded) => { if (!stale && loaded) setRows(loaded); })
      .catch((cause: unknown) => { if (!stale) setError(String(cause)); });
    return () => { stale = true; };
  }, [ready, visible]);

  if (error) return renderError(error, retry);
  if (!ready) return <TableStatus>{t("reader:attachmentViewer.indexingTable", { progress })}</TableStatus>;
  const { index, header, sampleRows } = ready;
  if (!index.rowCount) return <><TableStatus>{t("reader:attachmentViewer.emptyTable")}</TableStatus>{footer(0, 0)}</>;
  const rowCount = index.rowCount - 1;
  return (
    <>
      <AttachmentTableGrid
        header={header}
        sampleRows={sampleRows}
        rowCount={rowCount}
        columnCount={index.columnCount}
        getRow={(row) => rows?.get(row)}
        onVisibleRows={showRows}
      />
      {footer(rowCount, index.columnCount)}
    </>
  );
}
