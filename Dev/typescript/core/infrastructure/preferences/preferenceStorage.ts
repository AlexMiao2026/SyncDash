// Separate browser storage capabilities so read-only and write-only callers stay constrained.

export interface PreferenceStorageReader {
  getItem(key: string): string | null;
}

export interface PreferenceStorageWriter {
  setItem(key: string, value: string): void;
}

export interface PreferenceStorage extends PreferenceStorageReader, PreferenceStorageWriter {}

/** Avoid the constructor prefix that String(error) adds to warnings. */
export function preferenceErrorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
