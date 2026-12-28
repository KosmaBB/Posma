// The popup: the vault's logins for the page in this tab, filled on a click.
// It learns only the one site's logins, and a password only for the login it fills.
import { api, connect, fillForm, fillLogin, fillNewPassword, pageUrl, readLogin } from './native.js'

const t = (key, subs) => api.i18n.getMessage(key, subs) || key
const $ = (id) => document.getElementById(id)
const main = $('main')
const posma = connect()
let tab = null
let url = null

/** An element with text only: titles and logins never become markup. */
function el(tag, props = {}, children = []) {
  const node = Object.assign(document.createElement(tag), props)
  node.append(...children)
  return node
}

function show(...nodes) {
  main.replaceChildren(...nodes)
}

function note(text, warn = false) {
  $('note').textContent = text
  $('note').className = warn ? 'warn' : ''
}

/** The vault's own messages are already sentences; the relay's codes are not. */
function problem(answer) {
  const known = { no_host: 'err_no_host', app_closed: 'err_app_closed', no_vault: 'err_no_vault', alarm: 'err_alarm', no_keystore: 'err_no_keystore' }
  return known[answer.error] ? t(known[answer.error]) : answer.error
}

async function inPage(func, args) {
  const [first] = await api.scripting.executeScript({ target: { tabId: tab.id }, func, args })
  return first?.result
}

async function start() {
  document.documentElement.lang = api.i18n.getUILanguage()
  for (const node of document.querySelectorAll('[data-i18n]')) node.textContent = t(node.dataset.i18n)
  ;[tab] = await api.tabs.query({ active: true, currentWindow: true })
  url = pageUrl(tab)
  $('site').textContent = url ? url.hostname : '—'
  if (!url) return show(el('p', { className: 'text', textContent: t('not_a_page') }))
  const status = await posma.ask('status')
  if (!status.ok) return show(el('p', { className: 'text', textContent: problem(status) }))
  if (!status.data.initialized) return show(el('p', { className: 'text', textContent: t('no_vault_yet') }))
  return status.data.unlocked ? listLogins() : askPin(undefined, status.data.code_needed)
}

/** `needCode`: the vault also wants the 2FA code (modules/vault/src/two_factor.rs); `typed` keeps the PIN when only the code is missing. */
function askPin(message, needCode = false, typed = '') {
  $('lock').hidden = true
  $('actions').hidden = true
  // Any characters, NFC like the app, so the same PIN typed elsewhere matches.
  const pin = el('input', { type: 'password', autocomplete: 'off', maxLength: 128, value: typed, ariaLabel: t('pin') })
  const code = needCode && el('input', { type: 'text', inputMode: 'numeric', autocomplete: 'one-time-code', maxLength: 6, ariaLabel: t('code') })
  const button = el('button', { className: 'btn btn-primary', type: 'submit', textContent: t('unlock') })
  const parts = [el('span', { className: 'label', textContent: t('pin') }), pin]
  if (code) parts.push(el('span', { className: 'label', textContent: t('code') }), code)
  const form = el('form', {}, [...parts, button])
  form.addEventListener('submit', async (event) => {
    event.preventDefault()
    button.disabled = true
    const answer = await posma.ask('unlock', { pin: pin.value.normalize('NFC'), ...(code ? { code: code.value } : {}) })
    button.disabled = false
    if (!answer.ok) return askPin(problem(answer), needCode)
    const result = answer.data
    if (result.status === 'success') return listLogins()
    if (result.status === 'code_needed') return askPin(t('code_needed'), true, pin.value)
    const why = {
      wrong_pin: () => t('wrong_pin', [String(result.attempts_remaining)]),
      wrong_code: () => t('wrong_code', [String(result.attempts_remaining)]),
      locked_out: () => t('locked_out', [String(Math.ceil(result.retry_after_secs / 60))]),
      key_missing: () => t('key_missing'),
    }
    askPin(why[result.status]?.() ?? result.status, needCode || result.status === 'wrong_code')
  })
  show(form, ...(message ? [el('p', { className: 'warn', textContent: message })] : []))
  ;(typed && code ? code : pin).focus()
}

async function listLogins() {
  $('lock').hidden = false
  $('actions').hidden = false
  const answer = await posma.ask('site_logins', { url: url.href })
  if (!answer.ok) return show(el('p', { className: 'warn', textContent: problem(answer) }))
  // Cards and identities belong to no site, but only a secure page gets them.
  const forms = url.protocol === 'https:' ? await posma.ask('form_entries') : { ok: false }
  const formRows = forms.ok ? forms.data : []
  if (answer.data.length === 0 && formRows.length === 0) return show(el('p', { className: 'text', textContent: t('no_logins') }))
  const row = (title, sub, onFill) => {
    const fill = el('button', { className: 'btn btn-primary btn-mini', textContent: t('fill') })
    fill.addEventListener('click', () => onFill(fill))
    return el('div', { className: 'login' }, [el('div', {}, [el('b', { textContent: title }), el('small', { textContent: sub ?? '' })]), fill])
  }
  show(
    ...answer.data.map((login) => row(login.title, login.username, (button) => fillOne(login, button))),
    ...(formRows.length ? [el('span', { className: 'label', textContent: t('cards_and_identities') })] : []),
    ...formRows.map((entry) => row(entry.title, entry.last4 ? `•••• ${entry.last4}` : '', (button) => fillCard(entry, button))),
  )
  main.querySelector('button')?.focus()
}

async function fillOne(login, button) {
  button.disabled = true
  const answer = await posma.ask('site_fill', { id: login.id, url: url.href })
  if (!answer.ok) {
    button.disabled = false
    return note(problem(answer), true)
  }
  const result = await inPage(fillLogin, [url.origin, answer.data.username ?? '', answer.data.password])
  if (result === 'filled') return window.close()
  button.disabled = false
  note(t(result === 'moved' ? 'page_moved' : 'no_form'), true)
}

async function fillCard(entry, button) {
  button.disabled = true
  const answer = await posma.ask('form_fill', { id: entry.id })
  if (!answer.ok) {
    button.disabled = false
    return note(problem(answer), true)
  }
  const count = await inPage(fillForm, [url.origin, answer.data])
  if (count > 0) return window.close()
  button.disabled = false
  note(t('no_card_fields'), true)
}

$('lock').addEventListener('click', async () => {
  await posma.ask('lock')
  note('')
  askPin()
})

$('save').addEventListener('click', async () => {
  const typed = await inPage(readLogin, [url.origin])
  if (!typed) return note(t('nothing_typed'), true)
  const answer = await posma.ask('site_save', { url: url.href, username: typed.username, password: typed.password })
  if (!answer.ok) return note(problem(answer), true)
  note(t(`saved_${answer.data.status}`))
  listLogins()
})

// A new account: a strong password into the form, and into the vault at once, so it is never lost.
$('generate').addEventListener('click', async () => {
  const generated = await posma.ask('generate_password', { length: 20, upper: true, lower: true, digits: true, symbols: true })
  if (!generated.ok) return note(problem(generated), true)
  if (!(await inPage(fillNewPassword, [url.origin, generated.data]))) return note(t('no_new_password_field'), true)
  const typed = await inPage(readLogin, [url.origin])
  const answer = await posma.ask('site_save', { url: url.href, username: typed?.username ?? '', password: generated.data })
  if (!answer.ok) return note(problem(answer), true)
  note(t('generated_saved'))
  listLogins()
})

window.addEventListener('unload', () => posma.close())
start()
