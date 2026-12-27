// The try-it page. Loads the engine, packs what is in the left sheet, and
// shows the packed text, the token counts and the aliases.

const $ = (id) => document.getElementById(id)
const original = $('original')
const packed = $('packed')
const result = $('result')
const sampleButtons = [...document.querySelectorAll('[data-sample]')]
const number = new Intl.NumberFormat('en-US')

let steno = null

function show(state, pill, figure, why) {
  result.dataset.state = state
  $('state').textContent = pill
  $('figure').replaceChildren(...figure)
  $('why').textContent = why
}

function small(text) {
  const el = document.createElement('small')
  el.textContent = text
  return el
}

/** Puts packed text into the right sheet, with every alias marked. */
function render(text, changed) {
  packed.replaceChildren()
  const header = /^\[steno:3 (\S)[^\]\n]*\][^\n]*\n/.exec(text)
  if (!changed || !header || header[1] === 'r') {
    packed.textContent = text
    return
  }
  const marker = header[1]
  const bodyAt = text.indexOf('\n\n', header[0].length)
  const legend = bodyAt < 0 ? '' : text.slice(header[0].length, bodyAt + 1)
  const body = bodyAt < 0 ? text.slice(header[0].length) : text.slice(bodyAt + 1)

  const head = document.createElement('span')
  head.className = 'head'
  head.textContent = header[0]
  packed.append(head)

  const mark = (value) => {
    const el = document.createElement('mark')
    el.textContent = value
    return el
  }
  for (const line of legend.split('\n')) {
    if (!line) continue
    const at = line.indexOf('=')
    packed.append(mark(line.slice(0, at)), line.slice(at) + '\n')
  }
  const reference = new RegExp(`${marker.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}[1-9][0-9]*`, 'gu')
  let last = 0
  for (const match of body.matchAll(reference)) {
    packed.append(body.slice(last, match.index), mark(match[0]))
    last = match.index + match[0].length
  }
  packed.append(body.slice(last))
}

function renderAliases(aliases, marker) {
  const holder = $('aliases')
  if (!aliases.length) {
    const empty = document.createElement('p')
    empty.className = 'empty'
    empty.textContent = 'No aliases: the text was left as it is.'
    holder.replaceChildren(empty)
    return
  }
  const table = document.createElement('table')
  const head = table.createTHead().insertRow()
  for (const [title, cls] of [['Alias', ''], ['Used', 'number'], ['Stands for', '']]) {
    const th = document.createElement('th')
    th.scope = 'col'
    th.className = cls
    th.textContent = title
    head.append(th)
  }
  const body = table.createTBody()
  for (const alias of aliases) {
    const row = body.insertRow()
    const name = document.createElement('code')
    name.textContent = marker + alias.number
    row.insertCell().append(name)
    const uses = row.insertCell()
    uses.className = 'number'
    uses.textContent = `${number.format(alias.uses)}×`
    const value = row.insertCell()
    value.className = 'value'
    value.textContent = alias.value
  }
  holder.replaceChildren(table)
}

function update() {
  if (!steno) return
  const text = original.value
  if (!text) {
    $('original-count').textContent = ''
    packed.replaceChildren()
    renderAliases([], '')
    show('idle', 'Waiting for text', [], 'Paste something into the left sheet, or pick one of the samples.')
    return
  }
  let answer
  try {
    answer = steno.pack(text, { checksum: $('checksum').checked })
  } catch (error) {
    show('failed', 'Could not pack this', [], `The engine stopped: ${error.message}. Please report the text that did this.`)
    return
  }
  if (answer.error) {
    show('failed', 'Could not pack this', [], answer.error)
    return
  }
  $('original-count').textContent = `${number.format(answer.tokensBefore)} tokens`
  const marker = /^\[steno:3 (\S)/.exec(answer.text)?.[1] ?? ''
  const aliased = answer.changed && answer.aliases.length > 0
  render(answer.text, aliased)
  renderAliases(answer.aliases, marker)

  // The promise that matters: what the model reads can be turned back into
  // exactly what was pasted. Check it here too, every time.
  const back = steno.unpack(answer.text)
  if (back.error || back.text !== text) {
    show('failed', 'Restore check failed', [], 'Unpacking this did not give back the original. That is a bug: please report the text that did this.')
    return
  }

  if (aliased) {
    const saved = answer.tokensBefore - answer.tokensAfter
    const percent = ((saved / answer.tokensBefore) * 100).toFixed(1)
    show(
      'packed',
      `${percent}% fewer tokens`,
      [`${number.format(answer.tokensBefore)} → ${number.format(answer.tokensAfter)} `, small('tokens')],
      `${number.format(saved)} tokens saved with ${answer.aliases.length} ${answer.aliases.length === 1 ? 'alias' : 'aliases'}. Unpacking gives back your text exactly; this page just checked.`,
    )
  } else {
    show(
      'kept',
      answer.changed ? 'Wrapped, not packed' : 'Left as it is',
      [`${number.format(answer.tokensBefore)} `, small('tokens')],
      answer.changed
        ? 'This text already begins with a steno header, so it was wrapped in one more line to keep it restorable.'
        : (answer.why ?? 'There was nothing to gain.'),
    )
  }
}

let pending = 0
function soon() {
  clearTimeout(pending)
  pending = setTimeout(update, 150)
}

original.addEventListener('input', () => {
  for (const button of sampleButtons) button.setAttribute('aria-pressed', 'false')
  soon()
})
$('checksum').addEventListener('change', update)

async function loadSample(button) {
  try {
    const response = await fetch(`samples/${button.dataset.sample}`)
    if (!response.ok) throw new Error(`${response.status}`)
    original.value = await response.text()
    for (const other of sampleButtons) other.setAttribute('aria-pressed', String(other === button))
    update()
  } catch {
    show('failed', 'Sample not loaded', [], 'The sample text could not be fetched. Paste a text of your own instead.')
  }
}
for (const button of sampleButtons) button.addEventListener('click', () => loadSample(button))

// Copy button: one function, reached through an invoker command where the
// browser has them and through a click listener where it does not.
const timers = new WeakMap()
function report(button, ok) {
  const tip = button.nextElementSibling
  clearTimeout(timers.get(button))
  button.removeAttribute('data-copied')
  button.removeAttribute('data-failed')
  tip.textContent = ''
  button.setAttribute(ok ? 'data-copied' : 'data-failed', '')
  requestAnimationFrame(() => (tip.textContent = ok ? 'Copied' : 'Copy failed'))
  timers.set(button, setTimeout(() => {
    button.removeAttribute('data-copied')
    button.removeAttribute('data-failed')
    tip.textContent = ''
  }, 2000))
}
async function copy(button, target) {
  // textContent, not innerText: the packed text must be copied exactly.
  const text = target.textContent
  if (!text) return
  try {
    await navigator.clipboard.writeText(text)
    report(button, true)
  } catch {
    report(button, false)
  }
}
if ('CommandEvent' in window) {
  document.addEventListener('command', (event) => {
    if (event.command === '--copy') copy(event.source, event.target)
  }, true)
} else {
  document.addEventListener('click', (event) => {
    if (event.defaultPrevented) return
    const button = event.target.closest('button[command="--copy"]')
    const target = button && document.getElementById(button.getAttribute('commandfor'))
    if (target) copy(button, target)
  })
}

// Start: the page is readable at once, the engine arrives when it arrives.
async function start() {
  try {
    const [{ loadSteno }, { countTokens }, wasm] = await Promise.all([
      import('./steno.js'),
      import('./tokenizer.js'),
      fetch('steno.wasm').then((response) => {
        if (!response.ok) throw new Error(`steno.wasm: ${response.status}`)
        return response.arrayBuffer()
      }),
    ])
    steno = await loadSteno(wasm, countTokens)
  } catch (error) {
    show('failed', 'The engine did not load', [], `This browser or this page's host did not let the engine start (${error.message}). The command-line program does the same thing: cargo install --git https://github.com/deemuk123/steno`)
    return
  }
  if (original.value) update()
  else await loadSample(sampleButtons[0])
}
start()
