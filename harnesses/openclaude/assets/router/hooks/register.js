let catalog
let selectedInSession = false
let selectedEffort

const RESET = '\x1b[0m'
const DIM = '\x1b[2m'
const CYAN = '\x1b[36m'
const GREEN = '\x1b[32m'
const YELLOW = '\x1b[33m'
const RED = '\x1b[31m'
const METRICS_STATE = {plugin: 'openclaude-router', key: 'metrics'}

function createStats() {
  return {
    model: '',
    effort: '',
    contextWindow: 0,
    contextTokens: 0,
    contextPercent: null,
    totalInputTokens: 0,
    totalOutputTokens: 0,
    decodeTps: null,
    prefillTps: null,
  }
}

let stats = createStats()

function formatCount(n) {
  if (!Number.isFinite(n) || n <= 0) return '0'
  if (n >= 1_000_000) return (n / 1_000_000).toFixed(1).replace(/\.0$/, '') + 'M'
  if (n >= 100_000) return Math.round(n / 1000) + 'K'
  if (n >= 1000) return (n / 1000).toFixed(1).replace(/\.0$/, '') + 'K'
  return String(Math.round(n))
}

function formatRate(tps) {
  if (!Number.isFinite(tps) || tps <= 0) return '—'
  if (tps >= 1000) return (tps / 1000).toFixed(1).replace(/\.0$/, '') + 'K tok/s'
  if (tps >= 100) return Math.round(tps) + ' tok/s'
  return tps.toFixed(1) + ' tok/s'
}

function formatStatusLine(view) {
  const parts = []
  if (view.model) {
    const label = view.effort ? `${view.model} (${view.effort})` : view.model
    parts.push(`${CYAN}${label}${RESET}`)
  }
  if (view.contextWindow > 0) {
    const pct = Number.isFinite(view.contextPercent)
      ? Math.min(100, Math.max(0, Math.round(view.contextPercent)))
      : Math.min(100, Math.round((view.contextTokens / view.contextWindow) * 100))
    const color = pct >= 85 ? RED : pct >= 60 ? YELLOW : GREEN
    parts.push(`${color}ctx ${formatCount(view.contextTokens)}/${formatCount(view.contextWindow)} (${pct}%)${RESET}`)
  } else {
    parts.push(`ctx ${formatCount(view.contextTokens)}`)
  }
  parts.push(`gen ${formatRate(view.decodeTps)}`)
  parts.push(`prefill ${formatRate(view.prefillTps)}`)
  parts.push(`in ${formatCount(view.totalInputTokens)}`)
  parts.push(`out ${formatCount(view.totalOutputTokens)}`)
  return parts.join(` ${DIM}·${RESET} `)
}

async function publishMetrics($) {
  try {
    await $.state.set(METRICS_STATE, {...stats}, {lasts: 'transcript'})
  } catch {}
}

async function readMetricsState($) {
  try {
    const entry = await $.state.get(METRICS_STATE)
    if (entry?.value && typeof entry.value === 'object') return entry.value
  } catch {}
  return null
}

async function readSessionContext($) {
  try {
    const usage = await $.session.usage()
    if (usage?.context && typeof usage.context === 'object') return usage.context
  } catch {}
  return null
}

async function load($) {
  if (!catalog) {
    const home = await $.env.get('CLAUDE_CONFIG_DIR')
    catalog = JSON.parse(await $.fs.read(home + '/models.json'))
  }
  if (!Array.isArray(catalog.models) || typeof catalog.selected !== 'string') {
    throw new Error('Invalid model catalog')
  }
  return catalog
}

async function ensureStatsLoaded($) {
  if (stats.model && stats.contextWindow > 0) return
  try {
    const data = await load($)
    const model = stats.model || route(data, data.selected)
    const entry = data.models.find(m => m.id === model)
    stats.model = model
    if (entry?.context_window > 0) stats.contextWindow = entry.context_window
    if (!stats.effort) stats.effort = selectedEffort || entry?.reasoning?.default || ''
  } catch {
    const envModel = (await $.env.get('ANTHROPIC_MODEL'))?.trim()
    if (envModel && !stats.model) stats.model = envModel
    const envCtx = Number(await $.env.get('CLAUDE_CODE_MAX_CONTEXT_TOKENS'))
    if (Number.isFinite(envCtx) && envCtx > 0 && !stats.contextWindow) stats.contextWindow = envCtx
  }
}

async function defaults($, model) {
  const data = await load($)
  const entry = data.models.find(m => m.id === model)
  stats.model = model
  if (entry?.context_window > 0) {
    stats.contextWindow = entry.context_window
    await $.env.set('CLAUDE_CODE_MAX_CONTEXT_TOKENS', String(entry.context_window))
    await $.env.set('CLAUDE_CODE_AUTO_COMPACT_WINDOW', String(entry.context_window))
  } else {
    stats.contextWindow = 0
  }
  if (entry?.max_output_tokens > 0) {
    await $.env.set('CLAUDE_CODE_MAX_OUTPUT_TOKENS', String(entry.max_output_tokens))
  }
  stats.effort = selectedEffort || entry?.reasoning?.default || ''
  await $.env.set('ANTHROPIC_CUSTOM_MODEL_OPTION', model)
  await $.env.set('ANTHROPIC_DEFAULT_MODEL', model)
  await $.env.set('ANTHROPIC_DEFAULT_OPUS_MODEL', model)
  await $.env.set('ANTHROPIC_DEFAULT_SONNET_MODEL', model)
  await $.env.set('ANTHROPIC_DEFAULT_HAIKU_MODEL', model)
  await $.env.set('ANTHROPIC_DEFAULT_FABLE_MODEL', model)
  await $.env.set('CLAUDE_CODE_SUBAGENT_MODEL', model)
}

function findModel(models, requested) {
  if (typeof requested !== 'string' || !requested) return undefined
  const exact = models.find(m => m.id === requested)
  if (exact) return exact
  const bare = requested.replace(/\[1m\]$/i, '')
  if (bare !== requested) {
    const match = models.find(m => m.id === bare)
    if (match) return match
  }
  const lower = bare.toLowerCase()
  return models.find(m => m.id.toLowerCase() === lower)
}

function route(data, requested) {
  const available = data.models.filter(m => m.available !== false && m.kind !== 'embedding')
  const model = findModel(available, requested) || findModel(available, data.selected)
  if (!model) throw new Error('Selected model is offline. Use /router refresh and /router MODEL.')
  return model.id
}

async function refreshCatalog($, data, {strict = false} = {}) {
  const bin = await $.env.get('OPENCLAUDE_HARNESS_BIN')
  if (!bin) {
    if (strict) return {error: 'Launch with openclaude to enable discovery refresh.'}
    return {data}
  }
  try {
    const result = await $.process.run([bin, 'catalog', '--refresh'])
    if (!result || result.exitCode !== 0) {
      if (strict) return {error: 'Endpoint discovery failed; existing selection retained.'}
      return {data}
    }
    const fresh = JSON.parse(result.stdout)
    if (fresh.gateway_status !== 'ready') {
      if (strict) return {error: 'Endpoint unavailable; existing selection retained.'}
      return {data}
    }
    catalog = {...data, models: fresh.models}
    return {data: catalog}
  } catch {
    if (strict) return {error: 'Endpoint discovery failed; existing selection retained.'}
    return {data}
  }
}

export function register(on) {
  stats = createStats()

  on('session.start', async ($, e, next) => {
    const persisted = await readMetricsState($)
    stats = persisted ? {...createStats(), ...persisted} : createStats()
    const data = await load($)
    const initialModel = route(data, data.selected)
    await defaults($, initialModel)
    const requestedEffort = (await $.env.get('LLM_ROUTER_EFFORT'))?.trim()
    if (requestedEffort) {
      const entry = data.models.find(m => m.id === initialModel)
      const options = entry?.reasoning?.options || {}
      if (!Object.keys(options).length || Object.hasOwn(options, requestedEffort)) {
        await $.config.set({key: 'thinking', value: requestedEffort !== 'none'})
        selectedEffort = requestedEffort
        selectedInSession = true
        stats.effort = requestedEffort
      }
    }
    await publishMetrics($)
    await $.command.register({name: 'router', description: 'List, refresh or select endpoint models',
      argumentHint: '[refresh | MODEL [EFFORT] | effort EFFORT]'})
    return next(e)
  })

  on('command.run', {command: 'router'}, async ($, e) => {
    try {
      let data = await load($)
      const arg = e.args.trim()
      if (arg === 'refresh') {
        const refreshed = await refreshCatalog($, data, {strict: true})
        if (refreshed.error) return {text: refreshed.error}
        data = refreshed.data
      } else if (!arg) {
        data = (await refreshCatalog($, data)).data
      } else {
        const parts = arg.split(/\s+/)
        if (parts.length > 2) return {text: 'Use /router MODEL [EFFORT] or /router effort EFFORT.'}
        const requested = parts[0] === 'effort' ? data.selected : parts[0]
        let entry = data.models.find(m => m.id === requested && m.available !== false && m.kind !== 'embedding')
        if (!entry) {
          data = (await refreshCatalog($, data)).data
          entry = data.models.find(m => m.id === requested && m.available !== false && m.kind !== 'embedding')
        }
        if (!entry) {
          return {text: 'Model unavailable: ' + requested + '. Use /router refresh to rediscover models.'}
        }
        const options = entry.reasoning?.options || {}
        const effort = parts[1] || entry.reasoning?.default
        if (effort && Object.keys(options).length > 0 && !Object.hasOwn(options, effort)) {
          return {text: 'Unsupported reasoning level. Choose: ' + Object.keys(options).join(', ')}
        }
        if (effort) {
          const result = await $.config.set({key: 'thinking', value: effort !== 'none'})
          if (result?.deny) return {text: 'Reasoning selection was not applied: ' + result.deny}
        }
        selectedEffort = effort
        selectedInSession = true
        await defaults($, requested)
        catalog = data = {...data, selected: requested}
        await publishMetrics($)
        return {text: 'Model: ' + requested + (effort ? '\nReasoning: ' + effort : '')}
      }
      return {text: 'Model: ' + data.selected + '\n' + data.models
        .filter(m => m.kind !== 'embedding')
        .map(m => (m.available === false ? 'offline  ' : 'ready    ') + m.id
          + (m.reasoning?.options ? ' · ' + Object.keys(m.reasoning.options).join('/') : '')).join('\n')}
    } catch {
      return {text: 'Router could not read the model catalog. Restart openclaude or run /router refresh.'}
    }
  })

  on('classic.PostModelSwitch', async ($, e, next) => {
    const result = await next(e)
    try {
      const data = await load($)
      const model = route(data, e.to_model || e.requested_model)
      const explicitSwitch = e.source === 'picker' || e.source === 'command' || e.source === 'sdk'
      if (explicitSwitch) {
        selectedInSession = false
        selectedEffort = undefined
      } else if (model !== stats.model && selectedEffort) {
        const entry = data.models.find(m => m.id === model)
        const options = entry?.reasoning?.options || {}
        if (Object.keys(options).length > 0 && !Object.hasOwn(options, selectedEffort)) {
          selectedEffort = undefined
        }
      }
      if (model !== stats.model) stats.contextPercent = null
      await defaults($, model)
      catalog = {...data, selected: model}
      await publishMetrics($)
    } catch {}
    return result
  })

  on('turn.step', async function* ($, e, next) {
    let model
    try {
      const data = await load($)
      model = route(data, selectedInSession && !e.agentId ? data.selected : e.model)
      if (!e.agentId) {
        const prevModel = stats.model
        const prevContextWindow = stats.contextWindow
        const prevEffort = stats.effort
        await defaults($, model)
        if (stats.model !== prevModel || stats.contextWindow !== prevContextWindow || stats.effort !== prevEffort) {
          if (stats.model !== prevModel) stats.contextPercent = null
          await publishMetrics($)
        }
      }
    } catch {
      const answer = 'Router has no available model. Use /router refresh, then /router MODEL.'
      yield {kind: 'text', index: 0, text: answer}
      return {turnId: e.turnId, index: e.index, answer, toolUses: [], stopReason: 'end_turn', usage: null}
    }
    const step = {...e, model}
    if (selectedInSession && !e.agentId && selectedEffort && selectedEffort !== 'none') {
      step.effort = selectedEffort === 'thinking' ? 'high' : selectedEffort === 'minimal' ? 'low' : selectedEffort
    }
    if (e.agentId) {
      return yield* next(step)
    }
    const t0 = Date.now()
    let tFirst = null
    const stream = next(step)
    let item = await stream.next()
    while (!item.done) {
      if (tFirst === null && item.value?.kind && item.value.kind !== 'engine') {
        tFirst = Date.now()
      }
      yield item.value
      item = await stream.next()
    }
    const tEnd = Date.now()
    const result = item.value
    const usage = result?.usage
    if (usage) {
      const uncachedIn = (usage.input_tokens || 0) + (usage.cache_creation_input_tokens || 0)
      const totalIn = uncachedIn + (usage.cache_read_input_tokens || 0)
      const out = usage.output_tokens || 0
      stats.contextTokens = totalIn + out
      stats.contextPercent = null
      stats.totalInputTokens += totalIn
      stats.totalOutputTokens += out
      const prefillTokens = uncachedIn > 0 ? uncachedIn : totalIn
      const ttftSec = (tFirst !== null && tFirst > t0 ? tFirst - t0 : tEnd - t0) / 1000
      const decodeSec = (tFirst !== null && tEnd > tFirst ? tEnd - tFirst : tEnd - t0) / 1000
      if (prefillTokens > 0 && ttftSec > 0) stats.prefillTps = prefillTokens / ttftSec
      if (out > 0 && decodeSec > 0) stats.decodeTps = out / decodeSec
      await publishMetrics($)
    }
    return result
  })

  on('ui.render', {component: 'StatusLine'}, async ($, e, next) => {
    const stored = await readMetricsState($)
    const view = stored ? {...stats, ...stored} : {...stats}
    await ensureStatsLoaded($)
    if (!view.model) view.model = stats.model
    if (!view.effort) view.effort = stats.effort
    if (!view.contextWindow) view.contextWindow = stats.contextWindow

    const liveCtx = await readSessionContext($)
    if (liveCtx) {
      if (liveCtx.window > 0 && !view.contextWindow) view.contextWindow = liveCtx.window
      if (Number.isFinite(liveCtx.tokens) && liveCtx.tokens > 0) {
        view.contextTokens = liveCtx.tokens
        if (view.totalInputTokens === 0) view.totalInputTokens = liveCtx.tokens
      }
      if (Number.isFinite(liveCtx.percent) && (!liveCtx.window || !view.contextWindow || liveCtx.window === view.contextWindow)) {
        view.contextPercent = liveCtx.percent
      }
    }

    const line = formatStatusLine(view)
    const text = e.props?.text ? `${e.props.text} ${DIM}·${RESET} ${line}` : line
    return next({...e, props: {...e.props, text}})
  })
}
