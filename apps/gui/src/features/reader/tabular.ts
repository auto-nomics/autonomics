/**
 * Tabular attachment parsing for the attachment viewer.
 *
 * Delimited text (CSV/TSV) uses a small RFC 4180 parser; `.xlsx` is read
 * directly from the OOXML package (zip entries + worksheet XML) with no
 * spreadsheet dependency. Both return the same shape so the viewer does not
 * care where the cells came from.
 */

export type TableCell = {
  /** Display text (empty string for blank cells). */
  text: string;
  /** Numeric-looking cells are right-aligned. */
  numeric: boolean;
};

export type TableSheet = {
  name: string;
  /** `header` is the first row; `rows` are the remaining ones. */
  header: TableCell[];
  rows: TableCell[][];
  columns: number;
  /** Rows dropped because of the safety cap. */
  truncated: number;
};

/** Upper bounds so a huge sheet cannot freeze the UI. */
export const MAX_TABLE_ROWS = 5000;
export const MAX_TABLE_COLUMNS = 256;
/** Byte cap for reading delimited text (decoded as UTF-8). */
export const MAX_DELIMITED_BYTES = 16 * 1024 * 1024;
/** Byte cap for parsing a spreadsheet package. */
export const MAX_XLSX_BYTES = 32 * 1024 * 1024;

function buildTable(rawRows: string[][], name: string, cap: number): TableSheet {
  const kept = rawRows.slice(0, cap + 1);
  const columns = Math.min(
    MAX_TABLE_COLUMNS,
    kept.reduce((width, row) => Math.max(width, row.length), 0),
  );
  const toCells = (row: string[]) =>
    Array.from({ length: columns }, (_, index) => {
      const text = (row[index] ?? "").slice(0, 32768);
      return { text, numeric: isNumeric(text) };
    });
  const [first, ...rest] = kept;
  return {
    name,
    header: first ? toCells(first) : [],
    rows: rest.map(toCells),
    columns,
    truncated: Math.max(0, rawRows.length - kept.length),
  };
}

function isNumeric(text: string): boolean {
  return /^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(text);
}

/**
 * Parse RFC 4180 style delimited text: quoted fields, doubled quotes, and
 * line breaks inside quotes. An unclosed quote consumes the rest of the
 * input as one field instead of failing.
 */
export function parseDelimited(text: string, delimiter: "," | "\t" | ";" | "|"): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let quoted = false;
  let any = false;
  for (let index = 0; index < text.length; index += 1) {
    const char = text[index];
    if (quoted) {
      if (char === '"') {
        if (text[index + 1] === '"') {
          field += '"';
          index += 1;
        } else {
          quoted = false;
        }
      } else {
        field += char;
      }
      continue;
    }
    if (char === '"' && field === "") {
      quoted = true;
      any = true;
    } else if (char === delimiter) {
      row.push(field);
      field = "";
      any = true;
    } else if (char === "\n" || char === "\r") {
      if (char === "\r" && text[index + 1] === "\n") index += 1;
      row.push(field);
      // Skip blank lines between records.
      if (any || row.some((cell) => cell !== "")) rows.push(row);
      row = [];
      field = "";
      any = false;
    } else {
      field += char;
      any = true;
    }
  }
  if (any || field !== "" || row.length) {
    row.push(field);
    rows.push(row);
  }
  return rows;
}

type Delimiter = "," | "\t" | ";" | "|";

function guessDelimiter(text: string): Delimiter {
  const sample = text.slice(0, 64 * 1024);
  const firstLine = sample.split(/\r?\n/, 1)[0] ?? "";
  const candidates: Delimiter[] = [",", "\t", ";", "|"];
  let best: Delimiter = ",";
  let bestCount = 0;
  for (const candidate of candidates) {
    const count = firstLine.split(candidate).length - 1;
    if (count > bestCount) {
      best = candidate;
      bestCount = count;
    }
  }
  return best;
}

export function delimitedToTable(text: string, name: string, delimiter?: Delimiter): TableSheet {
  const separator = delimiter ?? guessDelimiter(text);
  return buildTable(parseDelimited(text, separator), name, MAX_TABLE_ROWS);
}

// ---------------------------------------------------------------------------
// XLSX (OOXML)
// ---------------------------------------------------------------------------

function decodeText(bytes: Uint8Array): string {
  return new TextDecoder("utf-8").decode(bytes);
}

/** Strip the leading slash and resolve a relationship target against its base part. */
function resolveTarget(base: string, target: string): string {
  if (target.startsWith("/")) return target.slice(1);
  const segments = base.split("/").slice(0, -1);
  for (const part of target.split("/")) {
    if (part === ".") continue;
    else if (part === "..") segments.pop();
    else segments.push(part);
  }
  return segments.join("/");
}

function xmlDocument(source: string, name: string): XMLDocument {
  const document = new DOMParser().parseFromString(source, "application/xml");
  if (document.getElementsByTagName("parsererror").length) {
    throw new Error(`Corrupt spreadsheet part: ${name}`);
  }
  return document;
}

/** Local-name lookup that is insensitive to the namespace prefix in use. */
function childrenByLocalName(parent: Element, localName: string): Element[] {
  return Array.from(parent.children).filter((child) => child.localName === localName);
}
function attributeByName(element: Element, localName: string): string | null {
  for (const attribute of Array.from(element.attributes)) {
    if (attribute.localName === localName) return attribute.value;
  }
  return null;
}

function textOf(cell: Element): string {
  return Array.from(cell.getElementsByTagName("*"))
    .filter((node) => node.localName === "t")
    .map((node) => node.textContent ?? "")
    .join("");
}

/** Excel serial date (days since 1899-12-30) → ISO-like local date/time. */
function serialToDateString(serial: number, withTime: boolean): string {
  const milliseconds = Math.round(serial * 24 * 60 * 60 * 1000);
  const date = new Date(milliseconds + Date.UTC(1899, 11, 30));
  if (Number.isNaN(date.getTime())) return String(serial);
  const pad = (value: number) => String(value).padStart(2, "0");
  const day = `${date.getUTCFullYear()}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())}`;
  if (!withTime) return day;
  return `${day} ${pad(date.getUTCHours())}:${pad(date.getUTCMinutes())}:${pad(date.getUTCSeconds())}`;
}

/** How a number format displays its value. */
const NUMBER = 0, DATE = 1, DATE_TIME = 2;

function dateKindFromCode(code: string): number {
  const stripped = code.replace(/"[^"]*"|\[[^\]]*\]|\\./g, "").toLowerCase();
  if (!/[ymdhs]/.test(stripped)) return NUMBER;
  // "General", "0.00E+00" style codes contain no date letters once cleaned.
  if (/^general$/.test(stripped)) return NUMBER;
  return /[hs]/.test(stripped) ? DATE_TIME : DATE;
}

/** numFmtId (per cell style index) → how that style displays its value. */
function dateFormatFlags(stylesSource: string | null): number[] {
  if (!stylesSource) return [];
  const styleSheet = xmlDocument(stylesSource, "xl/styles.xml");
  const custom = new Map<string, number>();
  for (const format of Array.from(styleSheet.getElementsByTagName("*"))) {
    if (format.localName !== "numFmt") continue;
    const id = attributeByName(format, "numFmtId");
    if (id) custom.set(id, dateKindFromCode(attributeByName(format, "formatCode") ?? ""));
  }
  // Built-in formats: 14–16 and 45 are dates, 17–22 and 46–47 are times.
  const builtIn = (id: number) =>
    id === 14 || id === 15 || id === 16 || id === 45 ? DATE
    : id >= 17 && id <= 22 || id === 46 || id === 47 ? DATE_TIME
    : NUMBER;
  const flags: number[] = [];
  const cellXfs = Array.from(styleSheet.getElementsByTagName("*")).find((node) => node.localName === "cellXfs");
  for (const xf of cellXfs ? childrenByLocalName(cellXfs, "xf") : []) {
    const id = Number(attributeByName(xf, "numFmtId") ?? "0");
    flags.push(custom.get(String(id)) ?? builtIn(id));
  }
  return flags;
}

function columnIndex(reference: string): number {
  const letters = reference.match(/^[A-Z]+/)?.[0] ?? "";
  let index = 0;
  for (const letter of letters) index = index * 26 + (letter.charCodeAt(0) - 64);
  return index ? index - 1 : 0;
}

export async function parseXlsx(bytes: Uint8Array): Promise<TableSheet[]> {
  if (bytes.length > MAX_XLSX_BYTES) {
    throw new Error(`Spreadsheet exceeds ${Math.round(MAX_XLSX_BYTES / 1024 / 1024)} MiB`);
  }
  const { unzipSync } = await import("fflate");
  // Only the parts a read needs: metadata, string table and worksheets.
  const entries = unzipSync(bytes, {
    filter: (file) =>
      file.name.startsWith("xl/") &&
      /\.xml$|\.rels$/.test(file.name) &&
      !/\/media\/|\/drawings\/|\/charts\/|\/theme\//.test(file.name),
  });
  const read = (name: string) => (entries[name] ? decodeText(entries[name]) : null);

  const workbookSource = read("xl/workbook.xml");
  if (!workbookSource) throw new Error("Not a spreadsheet: xl/workbook.xml is missing");
  const workbook = xmlDocument(workbookSource, "xl/workbook.xml");
  const relationshipTargets = new Map<string, string>();
  const relsSource = read("xl/_rels/workbook.xml.rels");
  if (relsSource) {
    for (const relation of Array.from(xmlDocument(relsSource, "workbook.xml.rels").getElementsByTagName("*"))) {
      if (relation.localName === "Relationship") {
        const id = attributeByName(relation, "Id");
        const target = attributeByName(relation, "Target");
        if (id && target) relationshipTargets.set(id, resolveTarget("xl/workbook.xml", target));
      }
    }
  }
  const sheets = Array.from(workbook.getElementsByTagName("*"))
    .filter((node) => node.localName === "sheet")
    .map((sheet) => ({
      name: attributeByName(sheet, "name") ?? "Sheet",
      target: attributeByName(sheet, "id"),
    }))
    .map((sheet, index) => ({
      name: sheet.name,
      // No relationship id: fall back to the conventional part name.
      xml: read(sheet.target ? relationshipTargets.get(sheet.target) ?? "" : "") ?? read(`xl/worksheets/sheet${index + 1}.xml`) ?? "",
    }))
    .filter((sheet) => sheet.xml);

  const sharedSource = read("xl/sharedStrings.xml");
  const shared = sharedSource
    ? childrenByLocalName(
        (Array.from(xmlDocument(sharedSource, "xl/sharedStrings.xml").getElementsByTagName("*")).find((node) => node.localName === "sst") ?? null) as Element,
        "si",
      ).map(textOf)
    : [];
  const dateFlags = dateFormatFlags(read("xl/styles.xml"));

  return xlsxToTables(
    sheets.map((sheet) => ({
      name: sheet.name,
      rows: sheetRows(xmlDocument(sheet.xml, "worksheet"), shared, dateFlags),
    })),
  );
}

function sheetRows(worksheet: XMLDocument, shared: string[], dateFlags: number[]): string[][] {
  const rows: string[][] = [];
  const body = Array.from(worksheet.getElementsByTagName("*")).find((node) => node.localName === "sheetData");
  if (!body) return rows;
  for (const row of childrenByLocalName(body, "row")) {
    if (rows.length > MAX_TABLE_ROWS) break;
    const values: string[] = [];
    let width = 0;
    for (const cell of childrenByLocalName(row, "c")) {
      const index = columnIndex(attributeByName(cell, "r") ?? "");
      if (index >= MAX_TABLE_COLUMNS) continue;
      const type = attributeByName(cell, "t");
      const value = childrenByLocalName(cell, "v")[0]?.textContent ?? "";
      let text = "";
      if (type === "inlineStr") {
        text = textOf(childrenByLocalName(cell, "is")[0] ?? cell);
      } else if (type === "s") {
        text = shared[Number(value)] ?? "";
      } else if (type === "b") {
        text = value === "1" ? "TRUE" : "FALSE";
      } else if (type === "str" || type === "e") {
        text = value;
      } else if (value !== "") {
        const styleIndex = Number(attributeByName(cell, "s") ?? "0");
        const display = dateFlags[styleIndex] ?? NUMBER;
        if (display !== NUMBER && Number.isFinite(Number(value))) {
          text = serialToDateString(Number(value), display === DATE_TIME);
        } else {
          text = value;
        }
      }
      values[index] = text;
      width = Math.max(width, index + 1);
    }
    // Skip entirely empty rows.
    if (values.some((cell) => cell !== undefined && cell !== "")) {
      rows.push(Array.from({ length: width }, (_, index) => values[index] ?? ""));
    }
  }
  return rows;
}

export function xlsxToTables(sheets: { name: string; rows: string[][] }[]): TableSheet[] {
  return sheets.map((sheet) => buildTable(sheet.rows, sheet.name, MAX_TABLE_ROWS));
}

/**
 * Parse legacy Excel `.xls` (BIFF5/BIFF8, SpreadsheetML XML, or HTML-backed `.xls`)
 * via SheetJS loaded on demand so the main bundle stays lean.
 */
export async function parseXls(bytes: Uint8Array): Promise<TableSheet[]> {
  if (bytes.byteLength > MAX_XLSX_BYTES) {
    throw new Error(`Spreadsheet exceeds ${Math.round(MAX_XLSX_BYTES / 1024 / 1024)} MiB`);
  }
  const XLSX = await import("xlsx");
  const workbook = XLSX.read(bytes, { type: "array", dense: true });
  const sheets = workbook.SheetNames.map((name) => {
    const sheet = workbook.Sheets[name];
    const rawRows = sheet
      ? XLSX.utils.sheet_to_json<unknown[]>(sheet, { header: 1, raw: false, defval: "" })
      : [];
    const rows: string[][] = [];
    for (const rawRow of rawRows) {
      if (!Array.isArray(rawRow)) continue;
      const cells = rawRow.slice(0, MAX_TABLE_COLUMNS).map((cell) => (cell == null ? "" : String(cell)));
      if (cells.some((cell) => cell !== "")) rows.push(cells);
    }
    return { name, rows };
  });
  return xlsxToTables(sheets);
}
