/** The POSMA logo. `onDark` is for bars that stay dark in the light theme too. */
export function Wordmark({ onDark }: { onDark?: boolean }) {
  return <span className={`wordmark${onDark ? ' wordmark--on-dark' : ''}`} role="img" aria-label="POSMA" />
}
