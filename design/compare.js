// The audit host stays mounted while the dialog owns two independent previews.
(() => {
  const trigger = document.getElementById('compare')
  trigger.setAttribute('aria-haspopup', 'dialog')
  trigger.addEventListener('click', openComparison)

  function currentApp() {
    const base = new URL('app.html', location.href)
    const matches = url => url && url.split(/[?#]/)[0] === base.href
    const link = [...document.links].find(a => matches(a.href))
    const frame = [...document.querySelectorAll('iframe')].find(f => matches(f.src) && !f.inert)
    return {
      url: link?.href || frame?.src || base.href,
      width: document.getElementById('width')?.valueAsNumber || frame?.clientWidth || 1280,
      height: document.getElementById('height')?.valueAsNumber || frame?.clientHeight || 800
    }
  }

  function experiment(path) {
    const match = /^test\/(\d{4}-\d{2}-\d{2})-test-[\p{L}\p{N}][\p{L}\p{N}_-]*\/(?:[\p{L}\p{N}_-]+\/)*[\p{L}\p{N}_-]+\.html$/u.exec(path)
    if (!match) return null
    const date = new Date(match[1])
    if (!Number.isFinite(date.getTime()) || date.toISOString().slice(0, 10) !== match[1]) return null
    return new URL(path, location.href).href
  }

  function pane(side) {
    return `<section aria-label="Preview ${side}">
      <div class="controls"><b>${side}</b><span class="source">Current app</span>
        <label>W <input type="number" aria-label="${side} width in pixels" min="100" max="8192" required></label>
        <label>H <input type="number" aria-label="${side} height in pixels" min="100" max="8192" required></label>
        <output></output>
      </div>
      <div class="stage"><div class="sheet"><iframe title="Preview ${side}"></iframe></div></div>
    </section>`
  }

  function openComparison() {
    const app = currentApp()
    const dialog = document.createElement('dialog')
    dialog.id = 'design-compare'
    dialog.setAttribute('aria-label', 'Compare designs')
    dialog.innerHTML = `<style>${styles}</style>
      <div class="controls">
        <strong>Compare designs</strong>
        <label><input type="checkbox"> Link sizes</label>
        <select aria-label="Preview scale"><option value="fit">Fit</option><option value="scroll">100% · Scroll</option></select>
        <button type="button" autofocus class="close">Close</button>
      </div>
      <form class="controls">
        <label for="compare-path">B test</label>
        <input id="compare-path" type="text" placeholder="test/YYYY-MM-DD-test-topic/app.html" aria-describedby="compare-help" spellcheck="false" autocomplete="off" required>
        <button type="submit">Load test</button>
        <button type="reset">Use app</button>
      </form>
      <div id="compare-help" role="status"></div>
      <div class="panes">${pane('A')}${pane('B')}</div>`

    const get = selector => dialog.querySelector(selector)
    const link = get('[type=checkbox]')
    const scale = get('select')
    const path = get('#compare-path')
    const help = get('#compare-help')
    const hint = 'Compare two widths in pixels, or load a local test in B. Link sizes to match A.'
    const panes = [...dialog.querySelectorAll('section')].map(section => ({
      inputs: [...section.querySelectorAll('input')],
      frame: section.querySelector('iframe'),
      stage: section.querySelector('.stage'),
      sheet: section.querySelector('.sheet'),
      output: section.querySelector('output')
    }))
    const [a, b] = panes
    function resize(view) {
      const { frame, stage, sheet, inputs, output } = view
      const [w, h] = inputs.map(input => input.valueAsNumber)
      if (!inputs.every(input => input.validity.valid)) return
      const zoom = scale.value === 'fit' ? Math.min(1, stage.clientWidth / w, stage.clientHeight / h) : 1
      frame.style.width = w + 'px'
      frame.style.height = h + 'px'
      frame.style.transform = 'scale(' + zoom + ')'
      sheet.style.width = Math.floor(w * zoom) + 'px'
      sheet.style.height = Math.floor(h * zoom) + 'px'
      output.value = Math.round(zoom * 100) + '%'
    }
    function update(view) {
      if (link.checked) {
        const other = view === a ? b : a
        view.inputs.forEach((input, i) => {
          if (input.validity.valid) other.inputs[i].value = input.value
        })
      }
      panes.forEach(resize)
    }

    const observer = new ResizeObserver(() => panes.forEach(resize))
    for (const view of panes) {
      const alternate = app.width > 900 ? 768 : 1280
      const width = view === a ? app.width : alternate
      view.inputs.forEach((input, i) => {
        input.value = Math.min(8192, Math.max(100, i ? app.height : width))
        input.addEventListener('input', () => update(view))
        input.addEventListener('change', () => input.reportValidity())
      })
      view.frame.src = app.url
      observer.observe(view.stage)
    }
    link.onchange = () => update(a)
    scale.onchange = () => update(a)
    help.textContent = hint

    function loadB(url, test) {
      get('section:last-child .source').textContent = test ? 'Test' : 'Current app'
      b.frame.title = test ? 'Preview B · ' + test : 'Preview B'
      // Browsers can fire load even for missing local files. Never claim a test succeeded.
      help.textContent = test ? 'Unverified local file · ' + test + ' — Check B for load errors.' : hint
      b.frame.src = url
    }
    get('form').onsubmit = event => {
      event.preventDefault()
      const url = experiment(path.value)
      if (url) return loadB(url, path.value)
      help.textContent = 'B unchanged. Use test/YYYY-MM-DD-test-topic/name.html with a valid date, letters, numbers, underscores or hyphens.'
      path.focus()
    }
    get('form').onreset = () => loadB(app.url, '')
    get('.close').onclick = () => dialog.close()
    dialog.onclose = () => {
      observer.disconnect()
      dialog.remove()
      trigger.focus()
    }
    document.body.append(dialog)
    dialog.showModal()
    update(a)
  }

  const styles = `
    #design-compare {
      color-scheme: light dark;
      --paper: light-dark(#f7f8fb,#1b2028); --ink: light-dark(#172232,#f2f5fc);
      --line: light-dark(#aab4c4,#687386); --accent: light-dark(#1558b3,#9ac5ff);
      background:var(--paper); color:var(--ink); font:13px/1.4 system-ui,sans-serif;
      width:98vw; height:98dvh; max-width:none; max-height:none; margin:auto; inset:0;
      box-sizing:border-box; padding:12px; border:1px solid var(--line); border-radius:14px;
      overflow:auto; box-shadow:0 16px 64px #0005;
      &[open] { display:grid; grid-template-rows:auto auto auto minmax(260px,1fr); gap:10px }
      &::backdrop { background:#080e1abb }
      & * { box-sizing:border-box; font:inherit; color:inherit; margin:0; min-width:0 }
      & .controls, & label { display:flex; align-items:center; gap:8px; flex-wrap:wrap }
      & label { gap:4px; flex-wrap:nowrap }
      & strong, & b { font-size:15px; font-weight:650 }
      & b { color:var(--accent) }
      & button, & select, & input:not([type=checkbox]) {
        height:30px; padding:4px 8px; background:light-dark(white,#282f3b); border:1px solid var(--line); border-radius:7px
      }
      & button, & select, & input[type=checkbox] { cursor:pointer; width:auto }
      & input[type=checkbox] { accent-color:var(--accent) }
      & button:hover { border-color:var(--accent); color:var(--accent) }
      & :focus-visible { outline:2px solid var(--accent); outline-offset:2px }
      & .close { margin-left:auto }
      & input[type=text] { flex:1 1 260px }
      & input[type=number] { width:74px; text-align:center; padding:4px; cursor:text }
      & input::placeholder { color:light-dark(#526074,#c4ccdb); opacity:1 }
      & [role=status] { font-size:12px; overflow-wrap:anywhere }
      & .panes { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:12px }
      & section { display:grid; grid-template-rows:auto minmax(0,1fr); gap:8px; min-height:0; padding:0 }
      & .source { margin-right:auto }
      & output { font-size:12px; font-variant-numeric:tabular-nums; text-align:right; width:38px }
      & .stage { display:flex; overflow:auto; background:light-dark(#dae1ea,#10141b); border-radius:8px; overscroll-behavior:contain }
      & .sheet { flex:none; overflow:hidden; margin:auto }
      & iframe { display:block; position:static; border:0; max-width:none; max-height:none; transform-origin:0 0 }
      @media (max-width:760px) {
        &[open] { grid-template-rows:auto auto auto minmax(480px,1fr) }
        & .panes { grid-template-columns:1fr; grid-template-rows:repeat(2,minmax(0,1fr)) }
      }
    }`
})()
