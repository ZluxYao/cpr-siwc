/**
 * Copies text to clipboard reliably inside both standard pages and CPR sandboxed iframes
 * where navigator.clipboard.writeText may reject with NotAllowedError/SecurityError.
 * Mounts the fallback textarea inside the active modal (when open) with preventScroll
 * so CPR's auto-resizing iframe and ZDialog's focus-trap never flicker or jump.
 */
export async function copyText(text: string): Promise<boolean> {
  if (!text) return false
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text)
      return true
    } catch {
      // Fall through to execCommand fallback for sandboxed iframes / non-secure origins.
    }
  }
  const prevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
  const host = (document.querySelector('[aria-modal="true"]') as HTMLElement | null) ?? document.body
  try {
    const ta = document.createElement('textarea')
    ta.value = text
    ta.setAttribute('readonly', '')
    ta.setAttribute('aria-hidden', 'true')
    ta.tabIndex = -1
    ta.style.position = 'fixed'
    ta.style.top = 'var(--visible-top, 0px)'
    ta.style.left = '0'
    ta.style.width = '1px'
    ta.style.height = '1px'
    ta.style.padding = '0'
    ta.style.border = '0'
    ta.style.opacity = '0'
    ta.style.pointerEvents = 'none'
    ta.style.fontSize = '16px'
    host.appendChild(ta)
    ta.focus({ preventScroll: true })
    ta.select()
    ta.setSelectionRange(0, text.length)
    const ok = document.execCommand('copy')
    host.removeChild(ta)
    if (prevFocus?.isConnected) {
      prevFocus.focus({ preventScroll: true })
    }
    return ok
  } catch {
    if (prevFocus?.isConnected) {
      prevFocus.focus({ preventScroll: true })
    }
    return false
  }
}

export function selectElementText(ev: MouseEvent) {
  const el = ev.currentTarget as HTMLElement | null
  if (!el || typeof window === 'undefined' || !window.getSelection) return
  const range = document.createRange()
  range.selectNodeContents(el)
  const sel = window.getSelection()
  sel?.removeAllRanges()
  sel?.addRange(range)
}
