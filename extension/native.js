// The extension's link to POSMA and the two functions it runs in a page.
// POSMA itself is the native messaging host (core/src-tauri/src/browser.rs):
// it relays each message to the running app, whose vault answers.

export const api = globalThis.browser ?? globalThis.chrome
const HOST = 'pro.posma.vault'

/** A port to POSMA. The host answers in order, so answers are matched to questions by position. */
export function connect() {
  const port = api.runtime.connectNative(HOST)
  const waiting = []
  let gone = null
  port.onMessage.addListener((answer) => waiting.shift()?.(answer))
  port.onDisconnect.addListener(() => {
    // Host not registered (integration off in POSMA) or killed: every question still gets an answer.
    gone = { ok: false, error: 'no_host', detail: api.runtime.lastError?.message ?? '' }
    while (waiting.length) waiting.shift()(gone)
  })
  return {
    ask(cmd, args = {}) {
      if (gone) return Promise.resolve(gone)
      return new Promise((resolve) => {
        waiting.push(resolve)
        port.postMessage({ cmd, ...args })
      })
    },
    close: () => port.disconnect(),
  }
}

/** The page's own URL, if logins can belong to it. */
export function pageUrl(tab) {
  try {
    const url = new URL(tab?.url ?? '')
    return url.protocol === 'https:' || url.protocol === 'http:' ? url : null
  } catch {
    return null
  }
}

// ---- run inside the page by scripting.executeScript: no outside references allowed below.

/** Fills the login form of `origin` (refuses if the tab has moved on). Returns 'filled', 'moved' or 'no_form'. */
export function fillLogin(origin, username, password) {
  if (location.origin !== origin) return 'moved'
  const shown = (el) => !el.disabled && !el.readOnly && el.getClientRects().length > 0 && getComputedStyle(el).visibility !== 'hidden'
  const set = (el, value) => {
    el.focus()
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, value)
    el.dispatchEvent(new Event('input', { bubbles: true }))
    el.dispatchEvent(new Event('change', { bubbles: true }))
  }
  const inputs = [...document.querySelectorAll('input')].filter(shown)
  const pw = inputs.find((el) => el.type === 'password')
  const textual = (el) => ['text', 'email', 'tel'].includes(el.type) && (!pw?.form || el.form === pw.form)
  const before = inputs.filter((el) => textual(el) && (!pw || el.compareDocumentPosition(pw) & Node.DOCUMENT_POSITION_FOLLOWING))
  const user = inputs.find((el) => el.autocomplete === 'username' && textual(el)) ?? before.at(-1)
  if (!pw && !user) return 'no_form'
  if (user && username) set(user, username)
  if (pw) set(pw, password)
  ;(pw ?? user).focus()
  return 'filled'
}

/** What the user typed into the login form of `origin`: { username, password }, or null. */
export function readLogin(origin) {
  if (location.origin !== origin) return null
  const shown = (el) => el.getClientRects().length > 0
  const inputs = [...document.querySelectorAll('input')].filter(shown)
  const pw = inputs.find((el) => el.type === 'password' && el.value)
  if (!pw) return null
  const textual = (el) => ['text', 'email', 'tel'].includes(el.type) && el.value && (!pw.form || el.form === pw.form)
  const user = inputs.find((el) => el.autocomplete === 'username' && textual(el)) ?? inputs.filter((el) => textual(el) && el.compareDocumentPosition(pw) & Node.DOCUMENT_POSITION_FOLLOWING).at(-1)
  return { username: user?.value ?? '', password: pw.value }
}

/** A new password into every empty password field of a sign-up form (it often asks twice). Returns how many. */
export function fillNewPassword(origin, password) {
  if (location.origin !== origin) return 0
  const fields = [...document.querySelectorAll('input[type=password]')].filter((el) => el.getClientRects().length > 0 && !el.disabled && !el.readOnly && (!el.value || el.autocomplete === 'new-password'))
  for (const el of fields) {
    el.focus()
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, password)
    el.dispatchEvent(new Event('input', { bubbles: true }))
    el.dispatchEvent(new Event('change', { bubbles: true }))
  }
  return fields.length
}

/** Card and identity fields into the matching inputs of `origin`: [[name, value], …] by the input's autocomplete, name, id, placeholder or label. Returns how many. */
export function fillForm(origin, pairs) {
  if (location.origin !== origin) return 0
  const kinds = [
    ['cc-number', /numer karty|card ?number/i],
    ['cc-csc', /cvv|cvc|kod bezp|security code/i],
    ['cc-exp', /wa[zż]n|expir|valid/i],
    ['cc-name', /nazwisko w[łl]a|holder|name on card|imi[eę] i nazwisko/i],
    ['given-name', /^(imi[eę]|first ?name|given)/i],
    ['family-name', /^(nazwisko|last ?name|surname|family)/i],
    ['email', /e-?mail/i],
    ['tel', /telefon|phone|tel\b/i],
    ['bday', /urodzenia|birth/i],
  ]
  const inputs = [...document.querySelectorAll('input')].filter((el) => !el.disabled && !el.readOnly && el.getClientRects().length > 0 && !['password', 'hidden', 'checkbox', 'radio', 'submit'].includes(el.type))
  const label = (el) => [el.name, el.id, el.placeholder, el.getAttribute('aria-label'), el.labels?.[0]?.textContent].join(' ')
  let filled = 0
  for (const [name, value] of pairs) {
    const kind = kinds.find(([, re]) => re.test(name))
    const el = kind ? inputs.find((i) => i.autocomplete === kind[0]) ?? inputs.find((i) => !i.value && kind[1].test(label(i))) : inputs.find((i) => !i.value && label(i).toLowerCase().includes(name.toLowerCase()))
    if (!el) continue
    el.focus()
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(el, value)
    el.dispatchEvent(new Event('input', { bubbles: true }))
    el.dispatchEvent(new Event('change', { bubbles: true }))
    filled += 1
  }
  return filled
}
