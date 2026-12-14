import type { CanvasSnapshot } from "./types";

const MAX_HISTORY = 100;

export class CanvasHistory {
  private stack: CanvasSnapshot[] = [];
  private cursor = -1;

  clear() {
    this.stack = [];
    this.cursor = -1;
  }

  seed(snapshot: CanvasSnapshot) {
    this.stack = [structuredClone(snapshot)];
    this.cursor = 0;
  }

  push(snapshot: CanvasSnapshot) {
    const cloned = structuredClone(snapshot);
    if (this.cursor < this.stack.length - 1) {
      this.stack = this.stack.slice(0, this.cursor + 1);
    }
    this.stack.push(cloned);
    if (this.stack.length > MAX_HISTORY) {
      this.stack.shift();
    }
    this.cursor = this.stack.length - 1;
  }

  canUndo(): boolean {
    return this.cursor > 0;
  }

  canRedo(): boolean {
    return this.cursor >= 0 && this.cursor < this.stack.length - 1;
  }

  undo(): CanvasSnapshot | null {
    if (!this.canUndo()) return null;
    this.cursor -= 1;
    return structuredClone(this.stack[this.cursor]);
  }

  redo(): CanvasSnapshot | null {
    if (!this.canRedo()) return null;
    this.cursor += 1;
    return structuredClone(this.stack[this.cursor]);
  }
}
