// Skip unknown schemes in native suggestions. A drive letter with two slashes still names a local path.
export function isLocalPathSuggestion(value: string): boolean {
  const path = value.trim();
  return !!path && (!/^[a-z0-9+.-]+:\/\//i.test(path) || /^[a-z]:\/\//i.test(path));
}

export function firstLocalPath(value: string): string | undefined {
  return value.split('\n').map((line) => line.trim()).find(isLocalPathSuggestion);
}
