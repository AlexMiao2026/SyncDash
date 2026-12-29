'use strict';
const find = selector => document.querySelector(selector);
const state = find('#state');
const { jobs, differences } = workspaceSample;
const matches = workspaceSample.identical.map(([path, size]) => [path, 'identical', size]);
const historyLabels = ['2 min ago · 28 items', 'Yesterday · 314 items', '1 target'];
const labels = {copy:'Copies', update:'Updates', move:'Moves', delete:'Deletes', conflict:'Conflicts', note:'Notes'};
const search = find('#search');
const selectedTypes = new Set();
const unchecked = new Set();
const decisions = new Map();
const folded = new Set();
let jobIndex = 0, targetIndex = 0, folder = '', identical = false, tree = true, full = false;
const demo = (title, message = 'This action is available in the desktop app. Sample files stay unchanged.') => {
  find('#share-setting').hidden = title !== 'Sync history';
  find('dialog h2').textContent = title;
  find('dialog p').textContent = message;
  find('dialog').showModal();
};
document.querySelectorAll('[data-demo]').forEach(button => button.onclick = () => demo(button.dataset.demo));
find('#theme').onchange = event => document.documentElement.dataset.theme = event.target.value;
find('#toggle').onclick = event => {
  find('#jobs').hidden = !find('#jobs').hidden;
  find('.app').classList.toggle('jobs-hidden', find('#jobs').hidden);
  event.currentTarget.setAttribute('aria-expanded', String(!find('#jobs').hidden));
};
find('.run-scope-toggle').onclick = event => {
  const closed = find('.run-scope-panel').classList.toggle('collapsed');
  find('.run-scope-head span').hidden = find('.run-scope-clear-all').hidden = closed;
  event.currentTarget.setAttribute('aria-expanded', String(!closed));
};
for (const id of ['log','autoscan']) find('#'+id).onclick = event => {
  const active = event.currentTarget.classList.toggle('on');
  event.currentTarget.setAttribute('aria-pressed', String(active));
  if (id === 'log') find('.logpanel').hidden = !active;
};
find('#history').onclick = () => demo('Sync history',
  'Save the agreed file list inside both folders. Use a separate local archive on each device. Compare reads both folders in full.');
find('#share-setting input').onchange = event => {
  find('#history-mode').textContent = event.target.checked ? 'Shared' : 'Local';
};
const panels = document.querySelectorAll('[data-inspect]');
for (const button of panels) button.onclick = () => {
  for (const other of panels) {
    other.classList.toggle('is-active', other === button);
    other.setAttribute('aria-pressed', String(other === button));
    find('#' + other.dataset.inspect).hidden = other !== button;
  }
  find('#check-inspection').hidden = ['events', 'snapshots', 'storage', 'undo', 'pairing', 'queue'].includes(button.dataset.inspect);
  find('#reload-inspection').hidden = ['snapshots', 'storage', 'undo', 'pairing', 'queue'].includes(button.dataset.inspect);
  find('#check-inspection').textContent = button.dataset.inspect === 'connections' ? 'Test connection' : 'Check sizes';
  find('.inspection-notice').textContent = '';
};
find('#keep-count').oninput = () => { find('#usage').hidden = true; };
function queueExample(name, priority, kind) {
  const card = document.createElement('article');
  card.className = 'check-result storage-preview';
  const summary = document.createElement('strong');
  const controls = document.createElement('div');
  controls.className = 'inspection-actions';
  const pause = document.createElement('button');
  const remove = document.createElement('button');
  pause.className = remove.className = 'btn';
  let paused = false;
  function show() {
    summary.textContent = [name, kind, priority, paused ? 'Paused' : 'Waiting'].join(' · ');
    pause.textContent = paused ? 'Resume' : 'Pause';
  }
  pause.onclick = () => { paused = !paused; show(); };
  remove.textContent = 'Remove';
  remove.onclick = () => card.remove();
  controls.append(pause, remove);
  card.append(summary, controls);
  show();
  find('#queue-items').append(card);
}
queueExample('Project files', 'High', 'Compare');
for (const id of ['queue-add', 'queue-sync']) find('#' + id).onclick = () =>
  queueExample('Windows studio', find('#queue-priority').value, id === 'queue-add' ? 'Compare' : 'Sync');
find('#retention-form').oninput = () => { find('#retention-report').hidden = true; };
find('#retention-preview').onclick = () => {
  find('#retention-report').hidden = false;
  find('#retention-confirm').textContent = find('#retention-auto').checked ? 'Apply and enable automatic cleanup' : 'Apply cleanup';
};
find('#retention-confirm').onclick = () => {
  find('#retention-report').hidden = true;
  find('#retention-status').textContent = find('#retention-auto').checked ? 'Automatic cleanup on' : 'Automatic cleanup off';
  demo('Cleaned 128 MiB');
};
find('#inspect-storage').onclick = () => {
  const keep = find('#keep-count');
  if (!keep.reportValidity() || !keep.value) return;
  const count = Math.max(0, 23 - keep.valueAsNumber);
  find('#usage').hidden = false;
  const repair = state.value === 'interrupted';
  find('#maintenance-note').textContent = repair
    ? 'Both preparation records match. Only the missing history will be written. Synced files stay unchanged.'
    : 'Each compacted version keeps its identifier for offline devices.';
  find('#maintain').textContent = repair ? 'Apply history repair' : 'Apply cleanup';
  find('#savings').textContent = repair ? 'Restore missing history on the target' : count + (count === 1 ? ' older version · ' : ' older versions · ') + (count * 4) + ' MiB reclaimable';
  find('#maintain').hidden = !repair && count === 0;
};
find('#maintain').onclick = () => {
  find('#usage').hidden = true;
  find('.inspection-notice').textContent = 'Sample history maintenance complete. Run Compare again before applying file changes.';
};
find('#load-snapshots').onclick = () => { find('#sample-versions').hidden = false; };
find('#check-inspection').onclick = event => {
  find('.inspection-notice').textContent = event.target.textContent === 'Check sizes'
    ? '24 MiB staged for the selected target.'
    : 'Target · win · Connected in 420 ms · Folder checked in 18 ms · Hard links, file flush and space checks available';
};
find('#reload-inspection').onclick = () => {
  find('.inspection-notice').textContent = 'Sample records refreshed.';
};
find('#open-recovery-job').onclick = () => {
  find('#log').click();
  find('.statusmsg').textContent = 'Studio library selected. Run Compare and review the remaining changes.';
};
find('#close-inspection').onclick = () => find('#log').click();
function clearScope() {
  selectedTypes.clear();
  folder = search.value = '';
  render();
}
jobs.forEach(([name, mode], index) => {
  const row = document.createElement('div');
  row.className = 'job';
  row.innerHTML = `<button class="job-select"><span class="jrow1"><span class="name">${name}</span><span class="mode ${mode}">${mode}</span></span><span class="jrow2">${historyLabels[index]}</span></button><button class="jedit" aria-label="Edit ${name}">✎</button>`;
  row.firstChild.onclick = () => {
    if (jobIndex === index) return;
    jobIndex = index;
    targetIndex = 0;
    state.value = 'ready';
    identical = false;
    unchecked.clear(); decisions.clear(); find('#usage').hidden = true; folded.clear(); clearScope();
  };
  row.lastChild.onclick = () => demo('Edit ' + name, jobs[index][3].startsWith('ssh://')
    ? 'Use an OpenSSH alias like ssh://studio/srv/Audio or enter ssh://user@host:2222/srv/Audio. Keep passwords out of the path. To reuse large file blocks, enable Delta updates and add |blocks to the SSH root. The server needs the matching SyncDash CLI and copy-data for uploads.'
    : undefined);
  find('.joblist').append(row);
});
for (const [type,label] of Object.entries(labels)) {
  const count = differences.filter(row => row[1] === type).length;
  const button = document.createElement('button');
  button.className = 'run-scope-facet result-type-' + type;
  button.disabled = !count;
  button.innerHTML = `<span>${label}</span><progress aria-hidden="true" max="12" value="${count}"></progress><span class="run-scope-facet-count">${count}</span>`;
  button.onclick = () => {
    if (selectedTypes.has(type)) selectedTypes.delete(type); else selectedTypes.add(type);
    render();
  };
  find(['note','conflict'].includes(type) ? '#reports' : '#actions').append(button);
}
for (const name of ['Design','Exports','Sound']) {
  const button = document.createElement('button');
  button.className = 'run-scope-any';
  button.innerHTML = `<span>${name}</span><span>${differences.filter(([path]) => path.startsWith(name+'/')).length}</span>`;
  button.onclick = () => {folder = folder === name ? '' : name; render()};
  find('#folders').append(button);
}
function render() {
  const [name, mode, source, ...targets] = jobs[jobIndex];
  const target = targets[targetIndex];
  document.querySelectorAll('.job').forEach((row, i) => row.classList.toggle('active', i === jobIndex));
  find('.tb-job').textContent = name;
  find('#source').value = source;
  find('#target').value = target;
  find('.pwarn').hidden = !target.startsWith('ssh://');
  find('.pwarn .vnote span').textContent = workspaceSample.sshTargetNote;
  const picker = find('.target-sel');
  picker.hidden = targets.length < 2;
  picker.replaceChildren(...targets.map((root, index) => new Option(`Target ${index + 1}/${targets.length} · ${root}`, index)));
  picker.selectedIndex = targetIndex;
  const ready = state.value === 'ready';
  find('.compare-workspace-notice').hidden = state.value !== 'expired';
  find('#repair-history').hidden = state.value !== 'interrupted';
  find('.result-bar').hidden = ready;
  find('.run-scope-panel').hidden = ready || identical;
  find('.result-bar-scope').hidden = find('.result-bar-view').hidden = identical;
  find('[data-demo="Export CSV"]').hidden = identical;
  for (const [id,active] of Object.entries({differences:!identical,identical,tree,list:!tree,full,relative:!full})) {
    find('#'+id).classList.toggle('is-active', active);
  }
  const rows = (identical ? matches : differences).filter(([path,type]) =>
    (identical || ((!selectedTypes.size || selectedTypes.has(type)) && (!folder || path.startsWith(folder+'/'))))
    && path.toLowerCase().includes(search.value.trim().toLowerCase()));
  find('#fold').hidden = !tree || identical;
  find('#fold span').textContent = folded.size ? 'Expand Folders' : 'Collapse Folders';
  const selected = rows.filter(([path,type]) => !unchecked.has(path) && (type !== 'conflict' || decisions.has(path)) && !identical);
  const transfer = selected.reduce((n,[,type,size]) => n + (['copy','update'].includes(type) ? size : 0), 0);
  find('.stats').hidden = ready || identical;
  find('.stats').innerHTML = ['copy','update','move','delete'].map(type =>
    `<span class="st result-type-${type}">${type} <b>${selected.filter(row => row[1] === type).length}</b></span>`
  ).join('') + `<b>${transfer} MiB</b>`;
  find('#review').textContent = 'Review ' + mode;
  find('#review').disabled = !['review', 'interrupted'].includes(state.value) || !selected.length;
  find('#review').onclick = () => demo('Review ' + mode, `${selected.length} selected · ${transfer} MiB to transfer. No changes can be applied in the demo.`);
  find('.run-scope-any').classList.toggle('on', !selectedTypes.size);
  for (const type of Object.keys(labels)) find('.result-type-'+type).classList.toggle('on', selectedTypes.has(type));
  document.querySelectorAll('#folders button').forEach(b => b.classList.toggle('on', b.firstChild.textContent === folder));
  const scope = [folder,...selectedTypes,search.value.trim()].filter(Boolean).join(' · ');
  find('#clear').disabled = !scope;
  find('.result-bar-scope-badge').textContent = scope || 'Any Difference';
  find('.result-bar-scope-counts').innerHTML = [['Found',12],['In Scope',rows.length],['Selected',selected.length]]
    .map(([label,count]) => `<div class="result-bar-scope-count${label === 'Selected' ? ' result-bar-scope-count-selected' : ''}"><dt>${label}</dt><dd>${count}</dd></div>`).join('');
  find('.statusmsg').textContent = ready ? 'Ready' : identical ? 'Identical files' : 'Compare complete';
  find('.counts').textContent = ready ? '' : 'Scanned 13 ⇄ 10 · Identical 3';
  const viewport = find('.results-viewport');
  if (ready || !rows.length) {
    viewport.innerHTML = '<div class="placeholder"><b class="placeholder-title"></b><span class="placeholder-desc"></span></div>';
    find('.placeholder-title').textContent = ready ? 'Ready to compare' : 'No matching files';
    find('.placeholder-desc').textContent = ready ? 'Compare both folders to review changes before applying them.' : 'Try a different search or clear the scope.';
    return;
  }
  viewport.innerHTML = '<table class="plan-table"><thead><tr><th>Sync</th><th>Source</th><th class="c-size">Size</th><th>Action</th><th>Target</th></tr></thead><tbody></tbody></table>';
  let previous = '';
  for (const [path,type,size,from] of rows) {
    const [group,file] = path.split('/');
    if (!identical && tree && previous !== group) {
      const header = find('tbody').insertRow();
      header.className = 'folder-group';
      header.innerHTML = `<td colspan="5"><button class="folder-group-toggle">${folded.has(group) ? '▸' : '▾'}  ${group}</button></td>`;
      header.querySelector('button').onclick = () => {
        if (folded.has(group)) folded.delete(group); else folded.add(group);
        render();
      };
      previous = group;
    }
    if (tree && !identical && folded.has(group)) continue;
    const row = find('tbody').insertRow();
    const value = root => full ? root+'/'+path : (tree && !identical ? file : path);
    row.innerHTML = `<td></td><td class="c-path">${type === 'delete' ? '—' : value(source)}</td><td class="c-size">${size} MiB</td><td><span class="plan-row-action result-type-${type}">${type}</span></td><td class="c-path">${type === 'copy' ? '—' : from || value(target)}</td>`;
    if (type === 'conflict') {
      const choice = document.createElement('select');
      choice.className = 'conflict-choice';
      choice.setAttribute('aria-label', 'Resolve ' + path);
      choice.disabled = !['review', 'interrupted'].includes(state.value);
      for (const [id, name] of [['', 'Skip conflict'], ['keep_source', 'Keep source'], ['keep_target', 'Keep target'], ['keep_both', 'Keep both']]) {
        choice.add(new Option(name, id));
      }
      choice.value = decisions.get(path) || '';
      choice.title = choice.value === 'keep_both'
        ? 'Keep the source at the original name. Save the target under a new name on both devices.'
        : 'The files differ. Select a version or leave this conflict unresolved.';
      choice.setAttribute('aria-description', choice.title);
      choice.onchange = () => {
        if (choice.value) decisions.set(path, choice.value); else decisions.delete(path);
        unchecked.delete(path);
        render();
      };
      row.cells[3].replaceChildren(choice);
    }
    if (!identical && (type !== 'conflict' || decisions.has(path))) {
      const box = document.createElement('input');
      box.type = 'checkbox'; box.checked = !unchecked.has(path); box.disabled = state.value === 'expired';
      box.setAttribute('aria-label','Include '+path);
      box.onchange = () => {if (box.checked) unchecked.delete(path); else unchecked.add(path); render()};
      row.cells[0].append(box);
    }
  }
}
find('.target-sel').onchange = event => {
  targetIndex = event.target.selectedIndex;
  state.value = 'ready';
  identical = false;
  unchecked.clear(); decisions.clear(); find('#usage').hidden = true; folded.clear(); clearScope();
};
state.onchange = () => {
  find('#usage').hidden = true;
  render();
};
search.oninput = render;
find('#fold').onclick = () => {
  if (folded.size) folded.clear();
  else for (const [path] of differences) folded.add(path.split('/')[0]);
  render();
};
find('#clear').onclick = clearScope;
find('.run-scope-clear-all').onclick = clearScope;
find('.run-scope-any').onclick = () => { selectedTypes.clear(); render() };
find('#compare').onclick = () => {state.value = 'review'; identical = false; unchecked.clear(); decisions.clear(); find('#usage').hidden = true; clearScope()};
for (const id of ['differences','identical']) find('#'+id).onclick = () => { identical = id === 'identical'; render() };
for (const id of ['tree','list']) find('#'+id).onclick = () => { tree = id === 'tree'; render() };
for (const id of ['relative','full']) find('#'+id).onclick = () => { full = id === 'full'; render() };
render();

find('#list-undo').onclick = () => { find('#undo-choices').hidden = false; };
for (const id of ['undo-path', 'undo-run']) find('#' + id).oninput = () => { find('#undo-plan').hidden = true; };
find('#undo-review').onclick = () => {
  const edited = find('#undo-run').selectedIndex === 1;
  find('#undo-plan').hidden = false;
  find('#undo-rows').textContent = edited ? 'Protected · notes.txt was edited after sync.' : 'Restore original · Target · ' + (find('#undo-path').value || 'Studio/mix.wav');
  find('#undo-apply').hidden = edited;
};
find('#undo-apply').onclick = () => { find('#undo-plan').hidden = true; demo('Undo complete'); };
for (const id of ['pair-code', 'pair-name', 'pair-alias']) find('#' + id).oninput = () => { find('#pair-plan').hidden = true; };
find('#pair-export').onclick = () => {
  find('#pair-plan').hidden = true;
  find('#pair-code').value = 'Sample only · Studio library';
};
for (const id of ['pair-preview', 'pair-import']) find('#' + id).onclick = () => {
  const baseline = id === 'pair-preview';
  find('#pair-plan').hidden = false;
  find('#pair-summary').textContent = baseline ? '320 matching files · Only shared history will be written.' : 'D:/Studio → ssh://mac/Users/alex/Studio · Report conflicts · Shared history';
  find('#pair-apply').textContent = baseline ? 'Apply baseline' : 'Create job';
};
find('#pair-apply').onclick = () => { find('#pair-plan').hidden = true; demo('Pairing complete'); };

find('#resident').onchange = e => {
  find('#login').disabled = !e.target.checked;
  if (!e.target.checked) find('#login').checked = false;
  find('#resident-state').textContent = e.target.checked ? 'Open SyncDash or quit from the menu bar or system tray.' : 'Closing the window will quit SyncDash.';
};
find('#pause-queue').onclick = e => {
  e.target.textContent = e.target.textContent === 'Pause queue' ? 'Resume queue' : 'Pause queue';
};
find('#preview-repair').onclick = () => { find('#repair-results').hidden = false; };
find('#apply-repair').onclick = () => { find('#repair-results').hidden = true; demo('Version index repaired'); };
