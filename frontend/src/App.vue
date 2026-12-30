<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { ZButton } from '@codex-proxy/ui/button'
import { ZInput } from '@codex-proxy/ui/input'
import { ZSwitch } from '@codex-proxy/ui/switch'
import {
  CheckCircle2,
  CircleAlert,
  Copy,
  ExternalLink,
  KeyRound,
  RefreshCw,
  Settings as SettingsIcon,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  Zap,
} from '@lucide/vue'
import ViewportDialog from './components/ViewportDialog.vue'
import { api } from './api'
import type { AccountRow, BeginAuthResult, BootstrapData, PluginSettings } from './types'

const data = ref<BootstrapData | null>(null)
const loading = ref(false)
const pending = ref('')
const notice = ref('')
const error = ref('')

const keyword = ref('')
const filterMode = ref<'all' | 'enabled' | 'bound' | 'verified' | 'unbound' | 'ineligible'>('all')

// Bind / Reauth modal
const authOpen = ref(false)
const authRow = ref<AccountRow | null>(null)
const authAgentName = ref('CPR-SIWC')
const authForceNew = ref(false)
const authSession = ref<BeginAuthResult | null>(null)
const authCallbackUrl = ref('')
const authError = ref('')
const copiedUrl = ref(false)

// Settings modal
const settingsOpen = ref(false)
const settingsDraft = ref<PluginSettings>({
  defaultAgentName: 'CPR-SIWC',
  verifyModel: 'gpt-5.4-mini',
  refreshLeadSeconds: 600,
  autoSyncAdapter: true,
})
const settingsRefreshInput = ref('600')
const settingsError = ref('')

// Unbind confirmation modal
const unbindOpen = ref(false)
const unbindTarget = ref<AccountRow | null>(null)
const unbindError = ref('')

const filteredRows = computed(() => {
  const rows = data.value?.items ?? []
  const kw = keyword.value.trim().toLowerCase()
  return rows.filter(r => {
    if (filterMode.value === 'enabled' && !(r.siwc?.enabled && r.siwc.eligibility !== 'ineligible')) return false
    if (filterMode.value === 'bound' && !r.siwc) return false
    if (filterMode.value === 'verified' && r.siwc?.eligibility !== 'verified') return false
    if (filterMode.value === 'unbound' && r.siwc) return false
    if (filterMode.value === 'ineligible' && r.siwc?.eligibility !== 'ineligible') return false
    if (!kw) return true
    const hay = [
      r.account.email,
      r.account.name,
      r.account.id,
      r.account.planType,
      r.account.outboundProxyName,
      ...r.account.groups,
      r.siwc?.agentName,
    ]
      .filter(Boolean)
      .join(' ')
      .toLowerCase()
    return hay.includes(kw)
  })
})

function formatRemaining(expiresAtMs: number): string {
  const diff = expiresAtMs - Date.now()
  if (diff <= 0) return '已过期'
  const mins = Math.ceil(diff / 60_000)
  if (mins < 60) return `${mins}m 后过期`
  const hours = Math.floor(mins / 60)
  const remM = mins % 60
  if (hours < 24) return remM ? `${hours}h${remM}m 后过期` : `${hours}h 后过期`
  const days = Math.floor(hours / 24)
  const remH = hours % 24
  return remH ? `${days}天${remH}h 后过期` : `${days}天 后过期`
}

function formatTime(ms?: number | null): string {
  if (!ms) return '—'
  return new Date(ms).toLocaleString('zh-CN', { hour12: false })
}

function eligibilityLabel(row: AccountRow): { text: string; tone: string } {
  if (!row.siwc) return { text: '未绑定', tone: '' }
  switch (row.siwc.eligibility) {
    case 'verified':
      return { text: '资格已通过', tone: 'tone-green' }
    case 'ineligible':
      return { text: '403 不可用', tone: 'tone-danger' }
    default:
      return { text: '待验证资格', tone: 'tone-warning' }
  }
}

async function loadBootstrap(silent = false) {
  if (!silent) loading.value = true
  error.value = ''
  try {
    data.value = await api.bootstrap()
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    if (!silent) loading.value = false
  }
}

function openAuthModal(row: AccountRow, forceNew = false) {
  authRow.value = row
  authAgentName.value = row.siwc?.agentName || data.value?.settings.defaultAgentName || 'CPR-SIWC'
  authForceNew.value = forceNew
  authSession.value = null
  authCallbackUrl.value = ''
  authError.value = ''
  copiedUrl.value = false
  authOpen.value = true
}

async function generateAuthUrl() {
  const row = authRow.value
  if (!row) return
  authError.value = ''
  pending.value = 'begin-auth'
  try {
    authSession.value = await api.beginAuth({
      accountId: row.account.id,
      agentName: authAgentName.value.trim() || undefined,
      forceNew: authForceNew.value,
    })
  } catch (e) {
    authError.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function copyAuthorizeUrl() {
  if (!authSession.value?.authorizeUrl) return
  try {
    await navigator.clipboard.writeText(authSession.value.authorizeUrl)
    copiedUrl.value = true
    setTimeout(() => { copiedUrl.value = false }, 2000)
  } catch {
    authError.value = '复制失败，请手动选中上方链接复制。'
  }
}

function openAuthorizeTab() {
  if (!authSession.value?.authorizeUrl) return
  window.open(authSession.value.authorizeUrl, '_blank', 'noopener,noreferrer')
}

async function submitCallback() {
  if (!authSession.value) return
  const cb = authCallbackUrl.value.trim()
  if (!cb) {
    authError.value = '请粘贴浏览器跳转后的完整回调地址（http://127.0.0.1:1455/auth/callback?...）。'
    return
  }
  authError.value = ''
  pending.value = 'complete-auth'
  try {
    await api.completeAuth({ sessionId: authSession.value.sessionId, callbackUrl: cb })
    const email = authRow.value?.account.email || authRow.value?.account.name || ''
    authOpen.value = false
    await loadBootstrap(true)
    notice.value = `已为 ${email} 完成 SIWC 凭据绑定（默认未开启，请点「验证资格」确认非 403 后再切换通道）。`
  } catch (e) {
    authError.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function verifyAccount(row: AccountRow) {
  error.value = ''
  notice.value = ''
  pending.value = `verify:${row.account.id}`
  try {
    const res = await api.verify({ accountId: row.account.id })
    await loadBootstrap(true)
    if (res.result.eligibility === 'verified') {
      notice.value = `${row.account.email || row.account.name}：${res.result.message}`
    } else {
      error.value = `${row.account.email || row.account.name}：${res.result.message}`
    }
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function toggleAccount(row: AccountRow, nextEnabled: boolean) {
  error.value = ''
  notice.value = ''
  pending.value = `toggle:${row.account.id}`
  try {
    const res = await api.toggle({ accountId: row.account.id, enabled: nextEnabled })
    await loadBootstrap(true)
    const label = row.account.email || row.account.name
    if (res.syncError) {
      notice.value = `已${nextEnabled ? '开启' : '关闭'} ${label} 的 SIWC 通道，但自动同步适配器失败：${res.syncError}（请点击右上角「同步适配器」）。`
    } else {
      notice.value = `已${nextEnabled ? '开启' : '关闭'} ${label} 的 SIWC 通道${res.adapterSynced ? '，适配器已自动热更新生效' : ''}。`
    }
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function refreshAccount(row: AccountRow) {
  error.value = ''
  notice.value = ''
  pending.value = `refresh:${row.account.id}`
  try {
    await api.refresh(row.account.id)
    await loadBootstrap(true)
    notice.value = `已刷新 ${row.account.email || row.account.name} 的 SIWC 访问令牌。`
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

function openUnbind(row: AccountRow) {
  unbindTarget.value = row
  unbindError.value = ''
  unbindOpen.value = true
}

async function confirmUnbind() {
  const row = unbindTarget.value
  if (!row) return
  unbindError.value = ''
  pending.value = `unbind:${row.account.id}`
  try {
    await api.unbind(row.account.id)
    unbindOpen.value = false
    await loadBootstrap(true)
    notice.value = `已解绑 ${row.account.email || row.account.name} 的 SIWC 凭据（CPR 原生 Codex OAuth 账号保留不变）。`
  } catch (e) {
    unbindError.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

async function syncAdapterNow() {
  error.value = ''
  notice.value = ''
  pending.value = 'sync-adapter'
  try {
    const res = await api.syncAdapter()
    await loadBootstrap(true)
    notice.value = `已同步 upstream_adapter 绑定（当前接管 ${res.enabledAccountIds.length} 个 SIWC 账号，配置版本 r${res.configRevision}）。`
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

function openSettings() {
  const cur = data.value?.settings
  settingsDraft.value = {
    defaultAgentName: cur?.defaultAgentName || 'CPR-SIWC',
    verifyModel: cur?.verifyModel || 'gpt-5.4-mini',
    refreshLeadSeconds: cur?.refreshLeadSeconds ?? 600,
    autoSyncAdapter: cur?.autoSyncAdapter ?? true,
  }
  settingsRefreshInput.value = String(settingsDraft.value.refreshLeadSeconds)
  settingsError.value = ''
  settingsOpen.value = true
}

async function submitSettings() {
  settingsError.value = ''
  const lead = Number(settingsRefreshInput.value.trim())
  if (!Number.isInteger(lead) || lead < 60 || lead > 3600) {
    settingsError.value = '提前刷新余量须为 60–3600 的整数秒。'
    return
  }
  pending.value = 'save-settings'
  try {
    await api.saveSettings({
      ...settingsDraft.value,
      defaultAgentName: settingsDraft.value.defaultAgentName.trim() || 'CPR-SIWC',
      verifyModel: settingsDraft.value.verifyModel.trim() || 'gpt-5.4-mini',
      refreshLeadSeconds: lead,
    })
    settingsOpen.value = false
    await loadBootstrap(true)
    notice.value = '已保存 SIWC 插件设置。'
  } catch (e) {
    settingsError.value = (e as Error).message
  } finally {
    pending.value = ''
  }
}

onMounted(() => {
  void loadBootstrap()
})
</script>

<template>
  <main class="page">
    <header class="topbar">
      <div>
        <div class="title-block">
          <h1>CPR SIWC 双授权</h1>
          <span v-if="data" class="ver-tag">v{{ data.version }}</span>
        </div>
        <p class="subtitle">
          挂载于 CPR 现有 OpenAI OAuth 账号：OA 保留额度与套餐同步，SIWC 独立加密托管并经 <span class="mono">upstream_adapter</span> 转发 <span class="mono">/v1/responses</span>。
        </p>
      </div>
      <div class="topbar-actions">
        <ZButton :loading="pending === 'sync-adapter'" :disabled="!!pending" @click="syncAdapterNow">
          <template #icon><Zap :size="15" /></template>
          同步适配器
        </ZButton>
        <ZButton :disabled="!!pending" @click="openSettings">
          <template #icon><SettingsIcon :size="15" /></template>
          插件设置
        </ZButton>
        <ZButton :loading="loading" :disabled="!!pending" @click="loadBootstrap()">
          <template #icon><RefreshCw :size="15" /></template>
          刷新
        </ZButton>
      </div>
    </header>

    <div v-if="data && !data.hasUpstreamBinding" class="notice tone-warning" role="status">
      <ShieldAlert :size="16" />
      <span>
        当前插件实例尚未绑定 <b>upstream_adapter（upstream 阶段）</b>，CPR 暂不会把任何流量路由到 SIWC。点击右侧「补全绑定并同步」即可自动添加 OpenAI 上游适配器绑定并热生效。
      </span>
      <ZButton class="notice-action" size="small" type="primary" :loading="pending === 'sync-adapter'" :disabled="!!pending" @click="syncAdapterNow">
        补全绑定并同步
      </ZButton>
    </div>

    <div v-if="data && !data.hasCustomEncryptionKey" class="notice tone-warning" role="status">
      <ShieldAlert :size="16" />
      <span>
        当前未在 CPR 插件实例配置中填写 <b>encryptionKey</b>（正使用实例派生密钥加密）。强烈建议前往「CPR 插件管理 → CPR SIWC 双授权 → 编辑配置」设置至少 16 位固定加密口令，避免实例重建后无法解密既有 SIWC 令牌。
      </span>
    </div>

    <div v-if="notice" class="notice tone-success" role="status">
      <CheckCircle2 :size="16" />
      <span>{{ notice }}</span>
      <button type="button" class="notice-close" aria-label="关闭提示" @click="notice = ''">×</button>
    </div>

    <div v-if="error" class="notice tone-danger" role="alert">
      <CircleAlert :size="16" />
      <span>{{ error }}</span>
      <button type="button" class="notice-close" aria-label="关闭错误" @click="error = ''">×</button>
    </div>

    <section v-if="data" class="kpi-grid">
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">
        <span class="kpi-label">OpenAI OAuth 账号</span>
        <strong class="kpi-val">{{ data.summary.totalOAuth }}</strong>
        <span class="kpi-sub">可挂载双授权的目标池</span>
      </button>
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'bound' }" @click="filterMode = 'bound'">
        <span class="kpi-label">已绑定 SIWC</span>
        <strong class="kpi-val">{{ data.summary.bound }}</strong>
        <span class="kpi-sub">AES-256-GCM 独立加密槽</span>
      </button>
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'enabled' }" @click="filterMode = 'enabled'">
        <span class="kpi-label">已启用 SIWC 通道</span>
        <strong class="kpi-val tone-teal">{{ data.summary.enabled }}</strong>
        <span class="kpi-sub">推理走 api.openai.com/v1</span>
      </button>
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'verified' }" @click="filterMode = 'verified'">
        <span class="kpi-label">资格验证通过</span>
        <strong class="kpi-val tone-green">{{ data.summary.verified }}</strong>
        <span class="kpi-sub">已确认非 403 可用</span>
      </button>
      <button type="button" class="kpi-card" :class="{ active: filterMode === 'ineligible' }" @click="filterMode = 'ineligible'">
        <span class="kpi-label">403 资格不可用</span>
        <strong class="kpi-val tone-red">{{ data.summary.ineligible }}</strong>
        <span class="kpi-sub">自动保留 OA 凭据</span>
      </button>
    </section>

    <section class="card-panel">
      <div class="toolbar">
        <div class="toolbar-left">
          <div class="search-box">
            <ZInput v-model="keyword" placeholder="搜索邮箱、名称、套餐、代理或分组…" clearable aria-label="搜索账号" />
          </div>
          <div class="filter-pills" role="tablist" aria-label="按绑定状态筛选">
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'all' }" @click="filterMode = 'all'">全部</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'enabled' }" @click="filterMode = 'enabled'">已启用 SIWC</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'verified' }" @click="filterMode = 'verified'">已通过验证</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'bound' }" @click="filterMode = 'bound'">已绑定</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'unbound' }" @click="filterMode = 'unbound'">未绑定</button>
            <button type="button" class="filter-pill" :class="{ active: filterMode === 'ineligible' }" @click="filterMode = 'ineligible'">403 异常</button>
          </div>
        </div>
        <span v-if="data" class="ver-tag">匹配 {{ filteredRows.length }} / {{ data.items.length }} 个</span>
      </div>

      <div class="table-wrap">
        <table v-if="filteredRows.length" class="siwc-table">
          <thead>
            <tr>
              <th>OpenAI OAuth 账号</th>
              <th>OA 状态 / 出口代理</th>
              <th>SIWC 资格与令牌</th>
              <th>推理通道（双授权开关）</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="row in filteredRows" :key="row.account.id">
              <td>
                <div class="acct-cell">
                  <span class="acct-main">{{ row.account.email || row.account.name || row.account.id }}</span>
                  <div class="acct-sub">
                    <span v-if="row.account.planType" class="tag-chip">{{ row.account.planType }}</span>
                    <span v-if="row.account.name && row.account.email && row.account.name !== row.account.email">{{ row.account.name }}</span>
                    <span v-for="g in row.account.groups.slice(0, 2)" :key="g" class="tag-chip">{{ g }}</span>
                  </div>
                </div>
              </td>
              <td>
                <div class="pill-row">
                  <span class="tag-chip" :class="row.account.enabled ? 'tone-green' : 'tone-warning'">
                    {{ row.account.enabled ? 'OA 启用' : 'OA 停用' }}
                  </span>
                  <span class="tag-chip">{{ row.account.outboundProxyName || '直连出口' }}</span>
                </div>
              </td>
              <td>
                <div class="pill-row">
                  <span class="tag-chip" :class="eligibilityLabel(row).tone">{{ eligibilityLabel(row).text }}</span>
                  <span v-if="row.siwc" class="tag-chip mono" :title="`client_id: ${row.siwc.clientIdPrefix}…`">{{ row.siwc.agentName }}</span>
                </div>
                <div v-if="row.siwc" class="meta-sub">
                  {{ formatRemaining(row.siwc.expiresAtMs) }}
                  <template v-if="row.siwc.checkedAtMs"> · 验于 {{ formatTime(row.siwc.checkedAtMs) }}</template>
                </div>
                <div v-if="row.siwc?.eligibilityError" class="err-hint">{{ row.siwc.eligibilityError }}</div>
                <div v-else-if="row.siwc?.lastRefreshError" class="err-hint">刷新报错：{{ row.siwc.lastRefreshError }}</div>
              </td>
              <td>
                <div class="channel-cell">
                  <ZSwitch
                    :model-value="!!(row.siwc?.enabled && row.siwc.eligibility !== 'ineligible')"
                    :disabled="!row.siwc || row.siwc.eligibility !== 'verified' || !!pending"
                    :aria-label="`切换 ${row.account.email || row.account.name} 的 SIWC 推理通道`"
                    @update:model-value="toggleAccount(row, Boolean($event))"
                  />
                  <span class="channel-label" :class="{ 'is-siwc': row.siwc?.enabled && row.siwc.eligibility !== 'ineligible' }">
                    {{ row.siwc?.enabled && row.siwc.eligibility !== 'ineligible' ? 'SIWC 推理中' : '原生 Codex OA' }}
                  </span>
                </div>
              </td>
              <td>
                <div class="row-actions">
                  <ZButton size="small" :disabled="!!pending" @click="openAuthModal(row, false)">
                    <template #icon><KeyRound :size="13" /></template>
                    {{ row.siwc ? '重授权' : '绑定 SIWC' }}
                  </ZButton>
                  <ZButton
                    v-if="row.siwc"
                    size="small"
                    type="primary"
                    :loading="pending === `verify:${row.account.id}`"
                    :disabled="!!pending"
                    @click="verifyAccount(row)"
                  >
                    <template #icon><ShieldCheck :size="13" /></template>
                    验证资格
                  </ZButton>
                  <ZButton
                    v-if="row.siwc"
                    size="small"
                    :loading="pending === `refresh:${row.account.id}`"
                    :disabled="!!pending"
                    @click="refreshAccount(row)"
                  >
                    刷令牌
                  </ZButton>
                  <ZButton
                    v-if="row.siwc"
                    size="small"
                    type="danger"
                    :disabled="!!pending"
                    title="解绑 SIWC（不删除 CPR 原生 OA 账号）"
                    @click="openUnbind(row)"
                  >
                    <template #icon><Trash2 :size="13" /></template>
                  </ZButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
        <div v-else class="empty-box">
          {{ loading ? '正在读取 CPR OpenAI OAuth 账号…' : '没有匹配的 OpenAI OAuth 账号。' }}
        </div>
      </div>
    </section>

    <!-- Bind / Reauth Modal -->
    <ViewportDialog v-model="authOpen" :title="authRow?.siwc ? '重新授权 SIWC 双授权凭据' : '绑定 SIWC 双授权凭据'" width="38rem">
      <div v-if="authRow" class="dlg-body">
        <p class="dlg-help">
          目标账号：<b>{{ authRow.account.email || authRow.account.name }}</b>（出口代理：{{ authRow.account.outboundProxyName || '直连' }}）。
          绑定过程绝不修改 CPR 原生 Codex OAuth 令牌。
        </p>

        <div class="step-box">
          <div class="step-title">
            <span>第 1 步：生成 OpenAI SIWC 授权链接</span>
            <ZButton
              v-if="authRow.siwc"
              size="small"
              :disabled="!!pending"
              @click="authForceNew = !authForceNew; authSession = null"
            >
              {{ authForceNew ? '改回复用原 client_id' : '强制重新注册新 client_id' }}
            </ZButton>
          </div>
          <div v-if="!authRow.siwc || authForceNew" class="dlg-field">
            <label class="dlg-label">应用标识（agent_name_hint）</label>
            <ZInput v-model="authAgentName" placeholder="如：CPR-SIWC" maxlength="64" />
          </div>
          <div>
            <ZButton type="primary" :loading="pending === 'begin-auth'" :disabled="!!pending" @click="generateAuthUrl">
              {{ authSession ? '重新生成授权链接' : '生成授权链接' }}
            </ZButton>
          </div>
          <template v-if="authSession">
            <div class="url-box">{{ authSession.authorizeUrl }}</div>
            <div class="pill-row">
              <ZButton size="small" @click="copyAuthorizeUrl">
                <template #icon><Copy :size="13" /></template>
                {{ copiedUrl ? '已复制' : '复制链接' }}
              </ZButton>
              <ZButton size="small" @click="openAuthorizeTab">
                <template #icon><ExternalLink :size="13" /></template>
                新窗口打开登录
              </ZButton>
              <span class="ver-tag">{{ authSession.isReauth ? '复用原 client_id + id_token_hint' : '首次动态注册' }}</span>
            </div>
          </template>
        </div>

        <div v-if="authSession" class="step-box">
          <div class="step-title"><span>第 2 步：粘贴浏览器回跳的完整回调 URL</span></div>
          <p class="dlg-help">在浏览器完成 ChatGPT 授权后，页面会跳转到 <span class="mono">http://127.0.0.1:1455/auth/callback?code=...&amp;state=...&amp;client_id=...</span>（打不开属正常），直接复制地址栏完整 URL 粘贴到下方：</p>
          <textarea
            v-model="authCallbackUrl"
            class="cb-textarea"
            placeholder="http://127.0.0.1:1455/auth/callback?code=...&state=...&client_id=..."
            aria-label="SIWC 回调 URL"
          />
        </div>
      </div>
      <template #footer>
        <div class="dlg-footer-stack">
          <div v-if="authError" class="notice tone-danger" role="alert">
            <CircleAlert :size="15" />
            <span>{{ authError }}</span>
          </div>
          <div class="dlg-footer-btns">
            <ZButton :disabled="!!pending" @click="authOpen = false">取消</ZButton>
            <ZButton
              type="primary"
              :loading="pending === 'complete-auth'"
              :disabled="!authSession || !authCallbackUrl.trim() || !!pending"
              @click="submitCallback"
            >
              兑换并加密保存
            </ZButton>
          </div>
        </div>
      </template>
    </ViewportDialog>

    <!-- Settings Modal -->
    <ViewportDialog v-model="settingsOpen" title="SIWC 插件设置" width="34rem">
      <div class="dlg-body">
        <div class="dlg-field">
          <label class="dlg-label">默认应用标识（agent_name_hint）</label>
          <ZInput v-model="settingsDraft.defaultAgentName" placeholder="CPR-SIWC" maxlength="64" />
        </div>
        <div class="dlg-field">
          <label class="dlg-label">资格验证测试模型</label>
          <ZInput v-model="settingsDraft.verifyModel" placeholder="gpt-5.4-mini" maxlength="128" />
          <p class="dlg-help">点击「验证资格」时向 <span class="mono">https://api.openai.com/v1/responses</span> 发送极简请求验证该号是否非 403。</p>
        </div>
        <div class="dlg-field">
          <label class="dlg-label">令牌提前刷新余量（秒）</label>
          <ZInput v-model="settingsRefreshInput" type="number" min="60" max="3600" placeholder="600" />
          <p class="dlg-help">访问令牌距过期不足该时长时自动单飞刷新（范围 60–3600 秒，严格遵守 OpenAI earliest_refresh_at）。</p>
        </div>
        <div class="switch-row">
          <div class="switch-row-text">
            <b>切换通道时自动同步适配器</b>
            <span>开启/关闭某号 SIWC 开关后自动递增 syncNonce 触发 CPR 热更新接管账号列表。</span>
          </div>
          <ZSwitch v-model="settingsDraft.autoSyncAdapter" />
        </div>
      </div>
      <template #footer>
        <div class="dlg-footer-stack">
          <div v-if="settingsError" class="notice tone-danger" role="alert">
            <CircleAlert :size="15" />
            <span>{{ settingsError }}</span>
          </div>
          <div class="dlg-footer-btns">
            <ZButton :disabled="!!pending" @click="settingsOpen = false">取消</ZButton>
            <ZButton type="primary" :loading="pending === 'save-settings'" :disabled="!!pending" @click="submitSettings">保存设置</ZButton>
          </div>
        </div>
      </template>
    </ViewportDialog>

    <!-- Unbind Confirm Modal -->
    <ViewportDialog v-model="unbindOpen" title="确认解绑 SIWC 凭据" width="30rem">
      <div v-if="unbindTarget" class="dlg-body">
        <p class="dlg-help">
          确定解绑 <b>{{ unbindTarget.account.email || unbindTarget.account.name }}</b> 的 SIWC 凭据？
          解绑后该账号将自动切回 CPR 原生 Codex OAuth 通道，不会影响原账号的分组、权重、额度或生命周期记录。
        </p>
      </div>
      <template #footer>
        <div class="dlg-footer-stack">
          <div v-if="unbindError" class="notice tone-danger" role="alert">
            <CircleAlert :size="15" />
            <span>{{ unbindError }}</span>
          </div>
          <div class="dlg-footer-btns">
            <ZButton :disabled="!!pending" @click="unbindOpen = false">取消</ZButton>
            <ZButton type="danger" :loading="pending.startsWith('unbind:')" :disabled="!!pending" @click="confirmUnbind">确认解绑</ZButton>
          </div>
        </div>
      </template>
    </ViewportDialog>
  </main>
</template>
