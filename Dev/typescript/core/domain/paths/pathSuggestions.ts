// Native dialogs and local-only suggestions must skip even unknown protocol names.
// Rust owns validation and routing. A drive letter followed by two slashes is still local.
export function isLocalPathSuggestion(value: string): boolean {
  const path = value.trim();
  return !!path && (!/^[a-z0-9+.-]+:\/\//i.test(path) || /^[a-z]:\/\//i.test(path));
}

export function firstLocalPath(value: string): string | undefined {
  return value.split('\n').map((line) => line.trim()).find(isLocalPathSuggestion);
}
