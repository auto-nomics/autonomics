// Read-only rendering path adapted from Orca v1.4.297 CsvGrid. See ORCA-LICENSE.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useVirtualizer } from '@tanstack/react-virtual'
import { Button } from '@/components/ui/button'
import { i18next } from '../i18n'
import { CsvColumnResizeHandle } from './csv-column-resize-handle'
import { CsvGridCell } from './csv-grid-cell'
type CsvColumnWidths = Record<number, number>

const ROW_HEIGHT = 28
// Keep the scroll surface below Chromium's layout extent limit.
const SCROLL_WINDOW_ROWS = 500_000

function columnLabel(index: number): string {
  let label = ''
  for (let value = index + 1; value > 0; value = Math.floor((value - 1) / 26)) {
    label = String.fromCharCode(65 + (value - 1) % 26) + label
  }
  return label
}

export function AttachmentTableGrid({
  header,
  rowCount,
  columnCount,
  sampleRows,
  getRow,
  onVisibleRows,
  getRowNumber,
  renderHeader,
  sort
}: {
  header: string[]
  rowCount: number
  columnCount: number
  sampleRows: readonly string[][]
  getRow: (index: number) => string[] | undefined
  onVisibleRows?: (first: number, last: number) => void
  getRowNumber?: (index: number) => number
  renderHeader?: (label: string, column: number) => React.ReactNode
  sort?: { column: number; direction: 'ascending' | 'descending' } | null
}): React.JSX.Element {
  const { t, language: intlLocale } = i18next
  const scrollRef = useRef<HTMLDivElement>(null)
  const [requestedWindowStart, setWindowStart] = useState(0)
  const windowStart = Math.min(
    requestedWindowStart,
    Math.floor(Math.max(0, rowCount - 1) / SCROLL_WINDOW_ROWS) * SCROLL_WINDOW_ROWS
  )
  const [localWidths, setLocalWidths] = useState<CsvColumnWidths>({})
  const widthOverrides = localWidths
  const rowNumberWidth = Math.max(48, String(rowCount).length * 8 + 16)
  const widths = useMemo(() => {
    const result = Array.from({ length: columnCount }, () => 80)
    for (const row of [header, ...sampleRows.slice(0, 200)]) {
      row.forEach((cell, index) => {
        if (index < columnCount) {
          result[index] = Math.max(result[index]!, Math.min(320, cell.length * 7 + 24))
        }
      })
    }
    return result
  }, [header, sampleRows, columnCount])
  const rows = useVirtualizer({
    count: Math.min(SCROLL_WINDOW_ROWS, Math.max(0, rowCount - windowStart)),
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 12,
    paddingStart: ROW_HEIGHT
  })
  const columns = useVirtualizer({
    horizontal: true,
    count: columnCount,
    getScrollElement: () => scrollRef.current,
    estimateSize: (index) => widthOverrides[index] ?? widths[index] ?? 80,
    paddingStart: rowNumberWidth,
    overscan: 2
  })
  useLayoutEffect(() => columns.measure(), [columns, widths])
  const virtualRows = rows.getVirtualItems()
  const virtualColumns = columns.getVirtualItems()
  const first = virtualRows[0]?.index
  const last = virtualRows.at(-1)?.index
  useEffect(() => {
    if (first !== undefined && last !== undefined) {
      onVisibleRows?.(first + windowStart, last + windowStart)
    }
  }, [first, last, windowStart, onVisibleRows])
  const resize = useCallback(
    (index: number, width: number) => {
      const next = { ...widthOverrides, [index]: width }
      setLocalWidths(next)
      columns.resizeItem(index, width)
    },
    [columns, widthOverrides]
  )
  const reset = (index: number): void => {
    const next = { ...widthOverrides }
    delete next[index]
    setLocalWidths(next)
    columns.resizeItem(index, widths[index] ?? 80)
  }
  const totalWidth = columns.getTotalSize()
  const gridTemplate = `${rowNumberWidth}px ${Math.max(0, (virtualColumns[0]?.start ?? rowNumberWidth) - rowNumberWidth)}px ${virtualColumns.map((column) => `${column.size}px`).join(' ')} ${Math.max(0, totalWidth - (virtualColumns.at(-1)?.end ?? rowNumberWidth))}px`
  const moveWindow = (start: number): void => {
    setWindowStart(start)
    scrollRef.current?.scrollTo({ top: 0 })
  }
  return (
    <>
      <div
        ref={scrollRef}
        data-testid="csv-scroll"
        className="relative min-h-0 flex-1 overflow-auto font-mono text-xs"
        tabIndex={0}
      >
        <div
          role="table"
          data-testid="csv-grid"
          aria-label={t('reader:attachmentViewer.tablePreview')}
          aria-rowcount={rowCount + 1}
          aria-colcount={columnCount + 1}
          className="relative min-w-full"
          style={{ width: totalWidth }}
        >
          <div
            role="row"
            aria-rowindex={1}
            className="sticky top-0 z-10 grid bg-muted/90 backdrop-blur"
            style={{ gridTemplateColumns: gridTemplate, height: ROW_HEIGHT }}
          >
            <div
              role="columnheader"
              aria-colindex={1}
              className="sticky left-0 z-20 flex items-center justify-end border-b border-r border-border/60 bg-muted px-2 font-normal text-muted-foreground"
            >
              #
            </div>
            <div aria-hidden="true" />
            {virtualColumns.map((column) => (
              <CsvGridCell
                key={column.key}
                header
                value={header[column.index] || columnLabel(column.index)}
                label={renderHeader?.(header[column.index] || columnLabel(column.index), column.index)}
                sort={sort?.column === column.index ? sort.direction : undefined}
                column={column.index}
              >
                <CsvColumnResizeHandle
                  index={column.index}
                  width={column.size}
                  onResize={resize}
                  onReset={reset}
                />
              </CsvGridCell>
            ))}
            <div aria-hidden="true" />
          </div>
          <div
            className="relative"
            style={{ height: Math.max(0, rows.getTotalSize() - ROW_HEIGHT) }}
          >
            {virtualRows.map((virtualRow) => {
              const index = virtualRow.index + windowStart
              const row = getRow(index)
              return (
                <div
                  role="row"
                  aria-rowindex={index + 2}
                  aria-busy={row === undefined}
                  key={virtualRow.key}
                  data-index={index}
                  data-context-row={getRowNumber?.(index) ?? index + 1}
                  className="group absolute left-0 top-0 grid hover:bg-accent/40"
                  style={{
                    gridTemplateColumns: gridTemplate,
                    height: ROW_HEIGHT,
                    width: totalWidth,
                    transform: `translateY(${virtualRow.start - ROW_HEIGHT}px)`
                  }}
                >
                  <div
                    role="rowheader"
                    aria-colindex={1}
                    className="sticky left-0 z-10 flex items-center justify-end border-b border-r border-border/40 bg-background px-2 text-muted-foreground group-hover:bg-accent"
                  >
                    {getRowNumber?.(index) ?? index + 1}
                  </div>
                  <div aria-hidden="true" />
                  {virtualColumns.map((column) => (
                    <CsvGridCell
                      key={column.key}
                      value={row ? (row[column.index] ?? '') : t('reader:attachmentViewer.loadingCell')}
                      column={column.index}
                    />
                  ))}
                  <div aria-hidden="true" />
                </div>
              )
            })}
          </div>
        </div>
      </div>
      {rowCount > SCROLL_WINDOW_ROWS && (
        <div className="flex items-center gap-2 border-t border-border px-3 py-1 text-xs text-muted-foreground">
          <Button
            variant="ghost"
            size="xs"
            disabled={windowStart === 0}
            onClick={() => moveWindow(Math.max(0, windowStart - SCROLL_WINDOW_ROWS))}
          >
            {t('reader:attachmentViewer.previousRows')}
          </Button>
          <span>
            {t('reader:attachmentViewer.rowWindow', {
              first: (windowStart + 1).toLocaleString(intlLocale),
              last: Math.min(rowCount, windowStart + SCROLL_WINDOW_ROWS).toLocaleString(intlLocale)
            })}
          </span>
          <Button
            variant="ghost"
            size="xs"
            disabled={windowStart + SCROLL_WINDOW_ROWS >= rowCount}
            onClick={() => moveWindow(windowStart + SCROLL_WINDOW_ROWS)}
          >
            {t('reader:attachmentViewer.nextRows')}
          </Button>
        </div>
      )}
    </>
  )
}
