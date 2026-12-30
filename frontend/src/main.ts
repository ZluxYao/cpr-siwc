import { createApp, h } from 'vue'
import { ZConfigProvider } from '@codex-proxy/ui/config-provider'
import { zhHans } from '@codex-proxy/ui/locale'
import App from './App.vue'
import '@codex-proxy/ui/styles.css'
import './utilities.css'
import './tokens.css'
import './motion.css'
import './base.css'
import './style.css'

const applyHostTheme = (ev?: Event) => {
  const detail = (ev as CustomEvent<{ theme?: string } | string> | undefined)?.detail
  const fromEvent = typeof detail === 'string' ? detail : detail?.theme
  const fromBridge = window.codexProxyPlugin?.theme
  const fromDom = document.documentElement.dataset.theme
  const next = (fromEvent === 'dark' || fromEvent === 'light')
    ? fromEvent
    : (fromBridge === 'dark' || fromBridge === 'light')
      ? fromBridge
      : (fromDom === 'dark' || fromDom === 'light')
        ? fromDom
        : (window.matchMedia?.('(prefers-color-scheme: dark)').matches ? 'dark' : 'light')
  document.documentElement.dataset.theme = next
  document.documentElement.style.colorScheme = next
  document.documentElement.classList.toggle('dark', next === 'dark')
}

applyHostTheme()
window.addEventListener('codex-proxy-themechange', applyHostTheme)
if (!window.codexProxyPlugin && window.matchMedia) {
  window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => applyHostTheme())
}

createApp({ render: () => h(ZConfigProvider, { locale: zhHans }, () => h(App)) }).mount('#app')
