// Adapted from Orca v1.4.297. See ORCA-LICENSE.
import {
  csvPageForRow,
  type CsvIndex,
  type CsvPageRange
} from './csv-byte-index'
import { CsvPreviewWorkerClient } from './csv-preview-worker-client'
import { CsvPreviewError } from './csv-preview-error'

const SCAN_BYTES = 256 * 1024
const CACHE_CELLS = 512 * 1024
const CACHE_BYTES = 8 * 1024 * 1024
const CACHE_PAGES = 64
type CachedPage = { rows: string[][]; cells: number; bytes: number }

export class CsvPagedPreview {
  private worker = new CsvPreviewWorkerClient()
  private cache = new Map<number, CachedPage>()
  private pendingPages = new Map<number, Promise<string[][]>>()
  private cacheCells = 0
  private cacheBytes = 0
  private canceled = false

  constructor(private readonly file: {
    size: number
    read: (start: number, end: number) => Promise<Uint8Array<ArrayBuffer>>
  }) {}

  async buildIndex(delimiter: string, onProgress: (bytes: number) => void): Promise<CsvIndex> {
    await this.worker.request({ kind: 'init', delimiter })
    for (let offset = 0; offset < this.file.size;) {
      const end = Math.min(this.file.size, offset + SCAN_BYTES)
      const bytes = await this.file.read(offset, end)
      this.checkCanceled()
      await this.worker.request({ kind: 'feed', bytes })
      offset = end
      onProgress(offset)
    }
    const value = await this.worker.request({ kind: 'finish' })
    if (value.kind !== 'index') {
      throw new Error('CSV worker did not return an index')
    }
    return value.index
  }

  async firstRows(index: CsvIndex): Promise<string[][]> {
    const firstPage = index.pages[0]
    return firstPage ? this.loadPage(0, firstPage) : []
  }

  async rows(
    index: CsvIndex,
    first: number,
    last: number,
    isStale: () => boolean
  ): Promise<Map<number, string[]> | null> {
    const rows = new Map<number, string[]>()
    const firstPage = csvPageForRow(index.pages, first + 1)
    const lastPage = csvPageForRow(index.pages, last + 1)
    for (let pageIndex = firstPage; pageIndex <= lastPage; pageIndex += 1) {
      this.checkCanceled()
      if (isStale()) {
        return null
      }
      const range = index.pages[pageIndex]
      if (!range) {
        continue
      }
      const page = await this.loadPage(pageIndex, range)
      page.forEach((row, offset) => {
        const bodyIndex = range.firstRow + offset - 1
        if (bodyIndex >= first && bodyIndex <= last) {
          rows.set(bodyIndex, row)
        }
      })
    }
    if (isStale()) {
      return null
    }
    return rows
  }

  private async loadPage(pageIndex: number, range: CsvPageRange): Promise<string[][]> {
    this.checkCanceled()
    const cached = this.cache.get(pageIndex)
    if (cached) {
      this.cache.delete(pageIndex)
      this.cache.set(pageIndex, cached)
      return cached.rows
    }
    const pending = this.pendingPages.get(pageIndex)
    if (pending) {
      return pending
    }
    const request = this.fetchPage(pageIndex, range).finally(() => this.pendingPages.delete(pageIndex))
    this.pendingPages.set(pageIndex, request)
    return request
  }

  private async fetchPage(pageIndex: number, range: CsvPageRange): Promise<string[][]> {
    const bytes = await this.file.read(range.start, range.end)
    this.checkCanceled()
    const value = await this.worker.request({ kind: 'parse', bytes, stripBom: range.start === 0 })
    if (value.kind !== 'rows' || value.rows.length !== range.rowCount) {
      throw new CsvPreviewError('page-boundary-mismatch')
    }
    this.checkCanceled()
    const entry = {
      rows: value.rows,
      cells: value.rows.reduce((sum, row) => sum + row.length, 0),
      bytes: range.end - range.start
    }
    this.cache.set(pageIndex, entry)
    this.cacheCells += entry.cells
    this.cacheBytes += entry.bytes
    while (
      this.cache.size > CACHE_PAGES ||
      this.cacheCells > CACHE_CELLS ||
      this.cacheBytes > CACHE_BYTES
    ) {
      const first = this.cache.keys().next().value
      if (first === undefined) {
        break
      }
      const evicted = this.cache.get(first)
      this.cacheCells -= evicted?.cells ?? 0
      this.cacheBytes -= evicted?.bytes ?? 0
      this.cache.delete(first)
    }
    return value.rows
  }

  close(): void {
    this.canceled = true
    this.clearCache()
    this.pendingPages.clear()
    this.worker.close()
  }

  private clearCache(): void {
    this.cache.clear()
    this.cacheCells = 0
    this.cacheBytes = 0
  }

  private checkCanceled(): void {
    if (this.canceled) {
      throw new CsvPreviewError('canceled')
    }
  }
}
