const padDigits = (value: number, width = 2) => String(value).padStart(width, '0');

/// Keep digit grouping consistent across webview locales.
const COUNT_FORMAT = new Intl.NumberFormat('en-US');

export function formatCount(value: number): string {
  return COUNT_FORMAT.format(value);
}

/// Match foundation::fmt::human_bytes half-even rounding. Only .25 and .75 tie at one decimal
/// in binary units. Powers of two test ties exactly, while toFixed rounds ties away from zero.
/// Iterative division avoids 32-bit truncation at TiB scale.
export function humanSize(bytes?: number): string {
  if (bytes === undefined) return '';
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let scaledBytes = bytes;
  let unitIndex = 0;
  while (scaledBytes >= 1024 && unitIndex < units.length - 1) {
    scaledBytes /= 1024;
    unitIndex++;
  }
  if (unitIndex === 0) return `${bytes} B`;
  const isTie = Number.isInteger(scaledBytes * 4) && !Number.isInteger(scaledBytes * 2);
  if (isTie) {
    const whole = Math.floor(scaledBytes);
    const evenTenth = scaledBytes - whole < 0.5 ? 2 : 8;
    return `${whole}.${evenTenth} ${units[unitIndex]}`;
  }
  return `${scaledBytes.toFixed(1)} ${units[unitIndex]}`;
}

export function formatFileTimestamp(timestampMs: number): string {
  if (!timestampMs) return '';
  const date = new Date(timestampMs);
  const monthDayAndTime = `${padDigits(date.getMonth() + 1)}-${padDigits(date.getDate())} ${padDigits(date.getHours())}:${padDigits(date.getMinutes())}`;
  return date.getFullYear() === new Date().getFullYear()
    ? monthDayAndTime
    : `${date.getFullYear()}-${monthDayAndTime}`;
}

export function formatRelativeTimestamp(timestampMs: number): string {
  const elapsedMs = Date.now() - timestampMs;
  if (elapsedMs < 60_000) return 'just now';
  if (elapsedMs < 3_600_000) return `${Math.floor(elapsedMs / 60_000)} min ago`;
  if (elapsedMs < 86_400_000) return `${Math.floor(elapsedMs / 3_600_000)} h ago`;
  return `${Math.floor(elapsedMs / 86_400_000)} d ago`;
}

export function formatLogTimestamp(timestampMs: number): string {
  const date = new Date(timestampMs);
  return `${padDigits(date.getHours())}:${padDigits(date.getMinutes())}:${padDigits(date.getSeconds())}.${padDigits(date.getMilliseconds(), 3)}`;
}

export function humanDuration(ms: number): string {
  const totalSeconds = Math.floor(ms / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  return hours > 0
    ? `${hours}:${padDigits(minutes)}:${padDigits(seconds)}`
    : `${minutes}:${padDigits(seconds)}`;
}

/// Two decimals keep slow transfers visible. Only Compare suppresses rates below 512 KiB/s.
export function humanByteRate(bytesPerSecond: number): string {
  return `${(bytesPerSecond / (1 << 20)).toFixed(2)} MiB/s`;
}

export function parentRelativePath(relativePath: string): string {
  const separatorIndex = relativePath.lastIndexOf('/');
  return separatorIndex < 0 ? '' : relativePath.slice(0, separatorIndex);
}

export function relativePathBaseName(relativePath: string): string {
  const separatorIndex = relativePath.lastIndexOf('/');
  return separatorIndex < 0 ? relativePath : relativePath.slice(separatorIndex + 1);
}

function displayPathSeparator(root: string): string {
  return root.includes('\\') ? '\\' : '/';
}

/// Match foundation::path::join_display by trimming all trailing separators of either kind, including on UNC roots.
export function joinDisplayPath(root: string, relativePath: string): string {
  const separator = displayPathSeparator(root);
  const normalizedRoot = root.replace(/[/\\]+$/, '');
  const nativeRelativePath = separator === '\\' ? relativePath.replace(/\//g, '\\') : relativePath;
  return normalizedRoot + separator + nativeRelativePath;
}
