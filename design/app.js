'use strict';

const windows = [...document.querySelectorAll('iframe')];
let audit = false;
const start = new URLSearchParams(location.search);
let active = windows.find(frame => frame.id === start.get('page')) || windows[0];
let theme = start.get('theme') === 'light' ? 'light' : 'dark';
document.documentElement.dataset.theme = theme;

function show(page, scenario) {
  const target = windows.find(frame => frame.id === page);
  if (!target) return;
  const previous = active;
  active = target;
  for (const frame of windows) frame.hidden = frame !== active;
  if (active !== previous) active.focus();
  active.contentWindow.postMessage({ type: 'preview', theme, scenario, audit }, '*');
}

addEventListener('message', ({ source, data }) => {
  if (source === parent && parent !== window && data?.type === 'review') {
    audit = true;
    theme = data.theme === 'light' ? 'light' : 'dark';
    document.documentElement.dataset.theme = theme;
    show(data.page, data.scenario);
    return;
  }
  if (source !== active.contentWindow) return;
  if (data?.type === 'navigate') show(data.page);
  if (data?.type === 'layout' && parent !== window) {
    parent.postMessage({ ...data, page: active.id }, '*');
  }
});

for (const frame of windows) {
  frame.addEventListener('load', () => {
    if (frame === active) show(frame.id, start.get('sample'));
  });
}
show(active.id, start.get('sample'));
