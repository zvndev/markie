import type { LibraryLimits, LibraryRecord, RecoveryRecord } from "./types";

export interface LibrarySnapshot { documents: unknown[]; recovery: unknown[] }
export interface LibraryChange<T> {
  value: T;
  putDocuments?: LibraryRecord[];
  deleteDocuments?: string[];
  putRecovery?: RecoveryRecord[];
  deleteRecovery?: [string, number][];
}
/** Callback is synchronous, so IndexedDB cannot auto-commit between CAS and writes. */
export interface LibraryStorageAdapter {
  readonly persistence: "indexeddb" | "memory";
  /** A readonly operation may request just one document and its complete history. */
  execute<T>(mode: "readonly" | "readwrite", limits: LibraryLimits, operation: (snapshot: LibrarySnapshot) => LibraryChange<T>, readId?: string): Promise<T>;
  close(): void;
}
