'use strict';

const find = selector => document.querySelector(selector);
const frame = find('iframe');
const page = find('#page');
const scenario = find('#scenario');
const theme = find('#theme');
const preset = find('#preset');
const width = find('#width');
const height = find('#height');
const sizes = {
  workspace: { default: [1280, 760], minimum: [860, 560] },
  progress: { default: [620, 500], minimum: [440, 380] },
};

function resize() {
  if (preset.value !== 'custom') {
    [width.value, height.value] = sizes[page.value][preset.value];
  }
  frame.width = width.value;
  frame.height = height.value;
}

function updateLink(sample) {
  const params = new URLSearchParams({ page: page.value, theme: theme.value });
  if (sample) params.set('sample', sample);
  find('#open-app').href = 'app.html?' + params;
}

function review(sample) {
  updateLink(sample || (page.value === scenario.dataset.page && scenario.value));
  document.documentElement.dataset.theme = theme.value;
  find('output').textContent = 'Checking layout…';
  find('ul').replaceChildren();
  resize();
  frame.contentWindow.postMessage({
    type: 'review', page: page.value, theme: theme.value, scenario: sample,
  }, '*');
}

addEventListener('message', ({ source, data }) => {
  if (source !== frame.contentWindow || data?.type !== 'layout' || !Object.hasOwn(sizes, data.page)) return;
  if (page.value !== data.page) {
    page.value = data.page;
    resize();
  }
  if (scenario.dataset.page !== data.page) {
    scenario.dataset.page = data.page;
    scenario.replaceChildren(...Object.entries(data.scenarios).map(([key, name]) => new Option(name, key)));
  }
  scenario.disabled = false;
  scenario.value = data.scenario;
  updateLink(data.scenario);
  const issues = data.issues;
  find('output').textContent = `${data.width} × ${data.height} px · ${issues.length ? issues.length + ' layout findings' : 'No overflow or clipping detected'}`;
  find('ul').replaceChildren(...issues.map(issue => {
    const item = document.createElement('li');
    item.textContent = issue;
    return item;
  }));
});

page.onchange = () => {
  scenario.disabled = true;
  review();
};
theme.onchange = preset.onchange = () => review();
scenario.onchange = () => review(scenario.value);
for (const input of [width, height]) {
  input.onchange = () => {
    input.value = Math.round(Math.min(+input.max, Math.max(+input.min, +input.value)));
    preset.value = 'custom';
    review();
  };
}
find('#check').onclick = () => {
  find('details').open = true;
  review();
};
frame.addEventListener('load', () => review());
review();
