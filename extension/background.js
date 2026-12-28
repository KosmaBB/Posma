// The keyboard shortcut: fill the best login for the page without opening
// the popup. Anything that needs the user (locked vault, several logins,
// none) opens the popup instead.
import { api, connect, fillLogin, pageUrl } from './native.js'

async function openPopup() {
  try {
    await api.action.openPopup()
  } catch {
    // Not every browser lets a shortcut open the popup; the toolbar button still does.
  }
}

api.commands.onCommand.addListener(async (command) => {
  if (command !== 'fill-login') return
  const [tab] = await api.tabs.query({ active: true, currentWindow: true })
  const url = pageUrl(tab)
  if (!url) return
  const posma = connect()
  try {
    const logins = await posma.ask('site_logins', { url: url.href })
    // Locked, closed, or a choice to make: the popup explains and asks.
    if (!logins.ok || logins.data.length === 0 || (logins.data.length > 1 && !logins.data[0].exact) || logins.data.filter((l) => l.exact).length > 1) {
      return openPopup()
    }
    const login = await posma.ask('site_fill', { id: logins.data[0].id, url: url.href })
    if (!login.ok) return openPopup()
    await api.scripting.executeScript({ target: { tabId: tab.id }, func: fillLogin, args: [url.origin, login.data.username ?? '', login.data.password] })
  } finally {
    posma.close()
  }
})
