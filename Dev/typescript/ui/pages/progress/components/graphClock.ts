/** A hidden graph needs only the latest snapshot when the window returns. */
export function observeGraphClock(
  page: EventTarget & { readonly hidden: boolean },
  advancing: boolean,
  paint: () => void,
): () => void {
  let timer: ReturnType<typeof setInterval> | undefined;
  const update = () => {
    clearInterval(timer);
    if (page.hidden) return;
    paint();
    if (advancing) timer = setInterval(paint, 100);
  };
  page.addEventListener('visibilitychange', update);
  update();
  return () => {
    page.removeEventListener('visibilitychange', update);
    clearInterval(timer);
  };
}
