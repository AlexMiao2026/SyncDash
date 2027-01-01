'use strict';

// Local file frames have opaque origins. Measure inside the page and only accept its parent.
function connectPreview(scenarios, current, select) {
  if (window === parent) return;
  const link = document.querySelector('[data-page]');
  link.addEventListener('click', event => {
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    parent.postMessage({ type: 'navigate', page: link.dataset.page }, '*');
  });
  let audit = false;
  let pending;
  function inspect() {
    if (!innerWidth || !innerHeight) return;
    const root = document.documentElement;
    const issues = [];
    const x = root.scrollWidth - innerWidth;
    const y = root.scrollHeight - innerHeight;
    if (x > 0 || y > 0) issues.push(`Document overflow · ${x} × ${y} px`);
    for (const el of document.body.querySelectorAll('*')) {
      if (!el.clientWidth || !el.clientHeight || el.closest('svg')) continue;
      const style = getComputedStyle(el);
      if (style.visibility !== 'visible') continue;
      const label = el.getAttribute('aria-label') || el.id || el.classList[0] || el.tagName;
      const clipped = (axis, amount) => {
        if (amount > 1 && ['hidden', 'clip'].includes(style['overflow' + axis])) {
          issues.push(`${label} · ${amount} px clipped on ${axis}`);
        }
      };
      clipped('X', el.scrollWidth - el.clientWidth);
      clipped('Y', el.scrollHeight - el.clientHeight);
    }
    parent.postMessage({
      type: 'layout', scenarios, scenario: current(), width: innerWidth, height: innerHeight, issues,
    }, '*');
  }
  function schedule() {
    if (!audit) return;
    clearTimeout(pending);
    pending = setTimeout(inspect, 80);
  }
  addEventListener('message', ({ source, data }) => {
    if (source !== parent || data?.type !== 'preview') return;
    document.documentElement.dataset.theme = data.theme === 'light' ? 'light' : 'dark';
    if (Object.hasOwn(scenarios, data.scenario)) select(data.scenario);
    audit = data.audit === true;
    schedule();
  });
  addEventListener('resize', schedule);
  new MutationObserver(schedule).observe(document.body, { attributes: true, childList: true, subtree: true });
}
