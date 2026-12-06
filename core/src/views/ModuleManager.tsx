import { useState } from 'react'
import type { AppState } from '../state/appState'
import { t } from '../i18n'
import { applyOrder, catalogNumbers, folderNumber, folders, modulesForOs, riskLabel, type ModuleDef } from '../data/modules'
import { installError, installModule, removeModule } from '../data/moduleFiles'

/**
 * Mind map: "Pełna lista dostępnych modułów, krytyczne i bardziej zagrażające
 * błędami krytycznymi dla systemu z odpowiednim alertem" + doinstalowanie /
 * odinstalowanie. Custom modules ("Tworzenie modułu") come later.
 */
export function ModuleManager({ app }: { app: AppState }) {
  const { onboarding, installedSet, setModuleInstalled, moduleOrder, linuxProfile, moduleFiles, refreshModuleFiles } = app
  const os = onboarding?.os ?? 'linux'
  const available = modulesForOs(os, linuxProfile)
  const numbers = catalogNumbers(os, linuxProfile)
  const [busy, setBusy] = useState<string | null>(null)
  const [failure, setFailure] = useState<{ id: string; error: string } | null>(null)

  /** On downloads the module, off deletes it; one without a file of its own only changes the choice. */
  async function toggle(m: ModuleDef, installed: boolean) {
    const file = moduleFiles?.[m.id]
    setBusy(m.id)
    setFailure(null)
    try {
      if (installed) {
        if (file === undefined || (await removeModule(m.id, m.name, file !== null))) setModuleInstalled(m.id, false)
      } else {
        if (file === null) await installModule(m.id)
        setModuleInstalled(m.id, true)
      }
    } catch (e) {
      setFailure({ id: m.id, error: installError(e) })
    } finally {
      setBusy(null)
      void refreshModuleFiles()
    }
  }

  return (
    <div className="view-enter" data-tour="manager">
      {folders.map((folder) => {
        const items = applyOrder(available.filter((m) => m.folder === folder.id), moduleOrder[folder.id])
        if (items.length === 0) return null
        return (
          <section key={folder.id} style={{ '--code': folder.gradient.g1 } as React.CSSProperties}>
            <div className="section-head">
              <h2>
                <span className="section-no">{folderNumber(folder.id)}</span>
                {folder.name}
              </h2>
              <span className="count">
                {t('manager.enabled', { n: items.filter((m) => installedSet.has(m.id)).length, total: items.length })}
              </span>
            </div>
            <div className="cat-list">
              {items.map((m) => {
                const installed = installedSet.has(m.id)
                const status =
                  busy === m.id
                    ? t(installed ? 'manager.removing' : 'manager.downloading')
                    : failure?.id === m.id
                      ? t('manager.failed', { error: failure.error })
                      : installed && moduleFiles?.[m.id] === null
                        ? t('manager.not-downloaded')
                        : null
                return (
                  <article key={m.id} className="cat-row" data-on={installed}>
                    <span className="cat-row__no">{numbers.get(m.id)}</span>
                    <div>
                      <h3 className="cat-row__name">{m.name}</h3>
                      <p className="cat-row__desc">{m.desc}</p>
                      {status && (
                        <p className="cat-row__desc" role="status" style={failure?.id === m.id ? { color: 'var(--critical)' } : undefined}>
                          {status}
                        </p>
                      )}
                    </div>
                    <span className="cat-row__meta">
                      <span className={`chip ${m.risk}`}>{riskLabel[m.risk]}</span>
                      {m.os.length === 3 ? (
                        <span className="chip os">{t('manager.os.all')}</span>
                      ) : (
                        m.os.map((o) => (
                          <span key={o} className="chip os">
                            {{ windows: 'Windows', linux: 'Linux', macos: 'macOS' }[o]}
                          </span>
                        ))
                      )}
                    </span>
                    <button
                      className={`toggle${installed ? ' on' : ''}`}
                      aria-pressed={installed}
                      aria-busy={busy === m.id}
                      disabled={busy !== null}
                      aria-label={t(installed ? 'manager.toggle.off' : 'manager.toggle.on', { name: m.name })}
                      onClick={() => void toggle(m, installed)}
                    />
                    <span className="code" />
                  </article>
                )
              })}
            </div>
          </section>
        )
      })}
    </div>
  )
}
