import { useEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'

export type MenuItem =
  | { group: string }
  | { separator: true }
  | { label: string; onSelect: () => void; danger?: boolean; current?: boolean }

interface Props {
  /** The button's text; `ariaLabel` when it is only a symbol. */
  label: string
  ariaLabel?: string
  items: MenuItem[]
  primary?: boolean
}

const GAP = 4

/**
 * A button that opens a list of actions under itself (the .ctx-menu look of
 * the disk map). Arrow keys move between items, Escape or a click elsewhere closes it.
 */
export function Menu({ label, ariaLabel, items, primary }: Props) {
  const [at, setAt] = useState<{ top: number; right: number } | null>(null)
  const button = useRef<HTMLButtonElement>(null)
  const list = useRef<HTMLDivElement>(null)

  const close = (refocus: boolean) => {
    setAt(null)
    if (refocus) button.current?.focus()
  }

  function open() {
    const r = button.current?.getBoundingClientRect()
    if (r) setAt({ top: r.bottom + GAP, right: window.innerWidth - r.right })
  }

  useEffect(() => {
    if (!at) return
    list.current?.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus()
    const outside = (e: MouseEvent) => {
      if (!list.current?.contains(e.target as Node) && !button.current?.contains(e.target as Node)) close(false)
    }
    const away = () => close(false)
    window.addEventListener('mousedown', outside)
    window.addEventListener('resize', away)
    window.addEventListener('blur', away)
    return () => {
      window.removeEventListener('mousedown', outside)
      window.removeEventListener('resize', away)
      window.removeEventListener('blur', away)
    }
  }, [at])

  function onKey(e: React.KeyboardEvent) {
    if (e.key === 'Escape' || e.key === 'Tab') return close(e.key === 'Escape')
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return
    e.preventDefault()
    const all = [...(list.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? [])]
    const i = all.indexOf(document.activeElement as HTMLButtonElement)
    all[(i + (e.key === 'ArrowDown' ? 1 : -1) + all.length) % all.length]?.focus()
  }

  return (
    <>
      <button
        ref={button}
        className={`btn btn-mini ${primary ? 'btn-primary' : 'btn-ghost'}`}
        aria-haspopup="menu"
        aria-expanded={!!at}
        aria-label={ariaLabel}
        onClick={() => (at ? close(false) : open())}
      >
        {label}
      </button>
      {at &&
        createPortal(
          // Fixed, out of the page's flow: the vault scrolls inside .content, which clips.
          <div ref={list} className="ctx-menu" role="menu" style={{ top: at.top, right: at.right, maxHeight: `calc(100vh - ${at.top + 12}px)`, overflowY: 'auto' }} onKeyDown={onKey}>
            {items.map((item, i) => {
              if ('group' in item) return <div key={i} className="ctx-menu__group">{item.group}</div>
              if ('separator' in item) return <div key={i} className="ctx-menu__sep" role="separator" />
              return (
                <button
                  key={i}
                  role="menuitem"
                  className={`ctx-menu__item ${item.danger ? 'ctx-menu__item--danger' : ''}`}
                  aria-current={item.current || undefined}
                  onClick={() => {
                    close(true)
                    item.onSelect()
                  }}
                >
                  {item.current ? '✓ ' : ''}
                  {item.label}
                </button>
              )
            })}
          </div>,
          document.body,
        )}
    </>
  )
}
