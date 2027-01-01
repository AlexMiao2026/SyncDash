const find = (selector) => document.querySelector(selector);
let state = 'running';
const action = find('#action');
const autoClose = find('#close');
const countdown = find('.countdown');
const pause = find('#pause');
const stop = find('#stop');
let lastActive = 'running';

// Fixed snapshots keep the preview inspectable without a timer or a connection to the engine.
const snapshots = {
  running:    { items: 1792, gib: 8.2, percent: 68, elapsed: '1:42', remaining: '0:47 remaining' },
  finalizing: { items: 2399, gib: 12, percent: 99, elapsed: '2:29', remaining: 'Finalizing…' },
  done:       { items: 2400, gib: 12, percent: 100, elapsed: '2:31', remaining: '—' },
  issues:     { items: 2399, gib: 11.9, percent: 99, elapsed: '2:30', remaining: '—' },
};

function plot(index, rate, fraction) {
  const card = document.querySelectorAll('.gwrap')[index];
  card.querySelector('.grate').textContent = rate;
  const curve = index === 0
    ? 'M0 90 L14 85 30 82 52 74 68 73 74 69 110 52 128 51 145 41 171 36 195 26 210 25 248 18 270 8 300 0'
    : 'M0 90 L26 79 40 78 46 72 59 72 104 51 117 50 130 50 159 46 169 37 218 29 235 23 250 23 268 17 300 0';
  const x = 298 * fraction + 1;
  card.querySelector('svg').innerHTML = `
    <path stroke="var(--line)" d="M0 27H300 M0 50H300 M0 73H300"/>
    <path stroke="var(--secondary-ink)" stroke-dasharray="4 4" d="M0 5H300 M299 5V95"/>
    <g transform="translate(1 ${95 - 90 * fraction}) scale(${fraction * 298 / 300} ${fraction})">
      <path d="${curve} V90 Z" fill="currentColor" fill-opacity=".16"/>
      <path d="${curve}" fill="none" stroke="currentColor" stroke-width="1.6" vector-effect="non-scaling-stroke"/>
    </g>
    <path stroke="var(--secondary-ink)" d="M${x} 4V96"/>`;
}

function render() {
  const mode = state;
  const paused = mode === 'paused';
  const stopped = mode === 'stopped';
  const done = mode === 'done';
  const issues = mode === 'issues';
  const finished = stopped || done || issues;
  const phase = paused || stopped ? lastActive : mode;
  const { items, gib, percent, elapsed, remaining } = snapshots[phase] || snapshots.running;
  const reconnecting = phase === 'reconnecting' && !finished;
  const download = phase === 'resumed' || phase === 'verifying';
  const waiting = reconnecting || paused || phase === 'indexing' || phase === 'verifying';
  const count = items.toLocaleString('en-US');
  const bytes = gib.toFixed(1) + ' GiB';
  const finalizing = phase === 'finalizing';
  const status = stopped ? `Canceled — ${count} applied, 0 skipped · ${elapsed} elapsed`
    : finished ? `Done — ${count} applied, 0 skipped, ${issues ? '1 error' : '0 errors'} · ${bytes} · ${elapsed} elapsed`
    : [paused && 'Paused', 'Sync', finalizing && 'Finalizing'].filter(Boolean).join(' — ');

  find('.pphase').textContent = status;
  find('.ppct').textContent = stopped ? 'Stopped' : percent + '%';
  find('.ppct').setAttribute('aria-valuenow', percent);
  find('.ppct').classList.toggle('err', stopped || issues);
  find('.ppct').classList.toggle('paused', paused);
  find('.st-ico').textContent = done ? '✓' : issues ? '⚠' : stopped ? '□' : paused ? 'Ⅱ' : '⟳';
  find('.st-detail').textContent = `${count} / 2,400 items · ${bytes} / 12.0 GiB`;
  plot(0, waiting ? '—' : finalizing ? '0.00 MiB/s' : '82.32 MiB/s', gib / 12);
  plot(1, waiting ? '—' : finalizing ? '0 items/s' : '18 items/s', items / 2400);
  find('#items').textContent = count + ' / 2,400';
  find('#items-left').textContent = (2400 - items).toLocaleString('en-US');
  find('#bytes').textContent = bytes + ' / 12.0 GiB';
  find('#bytes-left').textContent = gib === 12 ? '0 B' : gib === 11.9 ? '102.4 MiB' : '3.8 GiB';
  find('#time').textContent = elapsed;
  const transfer = find('.transfer');
  const path = 'Recordings/Session 12/Studio mix/Track 04.wav';
  const progress = phase === 'indexing' ? 0 : phase === 'verifying' || finished || finalizing ? 100 : 60;
  const resumed = download || reconnecting;
  const showFile = !stopped && !issues;
  find('.transfers').hidden = !showFile;
  find('.reconnect-note').hidden = !reconnecting;
  find('.reconnect-note').textContent = 'SSH disconnected (target) · Retry 4 in 5s';
  transfer.classList.toggle('waiting', paused || reconnecting);
  find('.transfer-direction').textContent = download ? '↓ Download' : '↑ Upload';
  find('.transfer-path').textContent = '‎' + path;
  find('.transfer-state').textContent = paused ? 'Paused' : reconnecting ? 'Reconnecting'
    : done || finalizing ? 'Complete' : phase === 'indexing' ? 'Matching blocks'
    : phase === 'verifying' ? 'Verifying' : 'Transferring';
  find('.transfer progress').value = progress;
  find('.transfer-amount').textContent = (progress / 20).toFixed(1) + ' / 5.0 GiB';
  find('.transfer-resume').textContent = resumed ? 'Resumed at 1.0 GiB' : '';
  find('.transfer-speed').textContent = !waiting && !finalizing && !finished ? '26 MiB/s · 0:25 left' : '';
  find('.transfer-fullpath').textContent = path;
  find('.transfer-payload').textContent = (download ? 'Received ' : 'Sent ') + (progress ? '1.0 GiB' : '0 B');
  find('.transfer-reused').textContent = 'Reused ' + (progress ? progress / 20 - 1 - Number(resumed) : 0) + ' GiB';
  find('.transfer-offset').textContent = resumed ? 'Resumed at byte 1,073,741,824' : '';
  find('#eta').textContent = finished ? '—' : paused ? 'Paused' : reconnecting ? 'Reconnecting…'
    : waiting ? find('.transfer-state').textContent : remaining;
  find('.curfile').textContent = finished || showFile ? '' : '\u200eRecordings/Session 12/Studio mix/Track 04.wav';
  find('.errsec').hidden = !issues;
  pause.disabled = stop.disabled = finished;
  pause.textContent = paused ? '▷  Continue' : 'Ⅱ  Pause';
  stop.textContent = finished ? 'Finished' : '□  Stop';
  action.disabled = autoClose.checked;
  countdown.hidden = !done || autoClose.checked || action.selectedIndex === 0;
  if (!countdown.hidden) {
    find('.countdown span').textContent = `${action.value} in 10s · Demo`;
    find('#cancel').focus();
  }
}

connectPreview({
  running: 'Syncing',
  reconnecting: 'Reconnecting',
  resumed: 'Resumed download',
  indexing: 'Matching blocks',
  verifying: 'Verifying',
  paused: 'Paused',
  finalizing: 'Finalizing',
  stopped: 'Stopped',
  issues: 'With issues',
  done: 'Completed',
}, () => state, value => {
  state = value;
  if (!['paused', 'stopped'].includes(state)) {
    lastActive = ['issues', 'done'].includes(state) ? 'running' : state;
  }
  render();
});
pause.onclick = () => {
  state = state === 'paused' ? lastActive : 'paused';
  render();
};
stop.onclick = () => {
  state = 'stopped';
  render();
};
find('.errhead').onclick = () => {
  const list = find('#issues');
  list.hidden = !list.hidden;
  find('.errhead').setAttribute('aria-expanded', String(!list.hidden));
  find('.errtip').textContent = list.hidden ? 'Expand details' : 'Collapse details';
};
find('#cancel').onclick = () => {
  countdown.hidden = true;
  action.focus();
};
document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape' && !countdown.hidden) find('#cancel').click();
});
autoClose.onchange = action.onchange = render;
render();
