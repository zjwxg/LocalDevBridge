export interface ProxyRule {
  path: string
  target: string
  stripPrefix: boolean
}

interface ProxySettings {
  proxyBase?: string
  proxyRules: ProxyRule[]
  fallbackTarget: string | null
}

export interface PathMapping {
  source: string
  destination: string
  override: string
}

function splitTarget(target: string) {
  try {
    const url = new URL(target)
    return { address: url.origin, path: url.pathname }
  } catch {
    return { address: target, path: '/' }
  }
}

function prefix(value: string) {
  const path = value.trim().replace(/\/\*$/, '/')
  return path.endsWith('/') ? path : `${path}/`
}

function address(value: string, label: string) {
  const input = value.trim()
  try {
    const url = new URL(input)
    if (/^https?:\/\/[^/?#\\\s]+\/?$/i.test(input) && !url.username && !url.password) {
      return url.origin
    }
  } catch {}
  throw new Error(`${label}请填写 HTTP 或 HTTPS 地址，例如 http://127.0.0.1:3000。`)
}

export function showProxySettings(settings: ProxySettings) {
  const primary = settings.proxyBase
    ?? splitTarget(settings.fallbackTarget ?? settings.proxyRules[0]?.target ?? '').address
  const mappings = settings.proxyRules.map(rule => {
    const target = splitTarget(rule.target)
    return {
      source: rule.path,
      destination: rule.stripPrefix ? prefix(target.path.replace(/\/+$/, '') || '/') : rule.path,
      override: target.address === primary ? '' : target.address,
    }
  })
  const fallback = settings.fallbackTarget === null ? '' : splitTarget(settings.fallbackTarget).address
  return {
    primary,
    mappings,
    fallback: settings.fallbackTarget !== null,
    fallbackOverride: fallback === primary ? '' : fallback,
  }
}

export function applyProxySettings(
  original: ProxySettings,
  draft: ReturnType<typeof showProxySettings>,
): ProxySettings {
  const primary = draft.primary.trim()
  if (!primary && draft.mappings.length === 0) return { proxyRules: [], fallbackTarget: null }
  const proxyBase = address(primary, '后端地址')
  const proxyRules = draft.mappings.map((mapping, index) => {
    const label = `第 ${index + 1} 条规则的`
    const source = prefix(mapping.source)
    const path = source.startsWith('/') ? source : `/${source}`
    if (path === '/') throw new Error(`${label}前端路径请填写前缀，例如 /api/。`)
    const origin = mapping.override.trim() ? address(mapping.override, `${label}后端地址`) : proxyBase
    const destination = mapping.destination.trim() ? prefix(mapping.destination) : path
    const previous = original.proxyRules.find(rule => rule.path === path)
    if (previous) {
      const target = splitTarget(previous.target)
      const oldDestination = previous.stripPrefix ? prefix(target.path.replace(/\/+$/, '') || '/') : path
      if (target.address === origin && oldDestination === destination) return previous
    }
    const stripPrefix = path !== destination
    if (stripPrefix && (!/^\/[a-z0-9./_%~-]*$/i.test(destination)
      || destination.includes('//') || /(?:^|\/)(?:\.|%2e){1,2}(?:\/|$)/i.test(destination))) {
      throw new Error(`${label}后端路径请填写 / 或有效的路径前缀，例如 /v1/。`)
    }
    return { path, target: stripPrefix ? origin + destination : origin, stripPrefix }
  })
  const fallbackTarget = proxyRules.length === 0 ? proxyBase
    : draft.fallback ? (draft.fallbackOverride.trim() ? address(draft.fallbackOverride, '未匹配请求的后端地址') : proxyBase)
      : null
  return { proxyBase, proxyRules, fallbackTarget }
}
