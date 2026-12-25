import {execFile} from 'node:child_process'
import {promisify} from 'node:util'
import {readFile} from 'node:fs/promises'

const execute = promisify(execFile)

function parseCloudPolicy() {
  try {
    const raw = process.env.OPENCODE_HARNESS_CLOUD_POLICY
    if (raw) return JSON.parse(raw)
  } catch {}
  return {mode: 'none', allowed: []}
}

export default {
  id: 'llm.harness-router',
  async setup(context) {
    const cloud = parseCloudPolicy()
    const gateway = await loadGateway(context).catch((err) => {
      console.error(`Local endpoint unavailable (${err?.message || 'error'}).`)
      return null
    })
    const registration = await context.provider.transform(editor => {
      if (cloud.mode !== 'all') {
        const allowed = new Set((cloud.allowed || []).map(x => String(x).toLowerCase()))
        for (const {provider} of editor.list()) {
          if (cloud.mode === 'none' || !allowed.has(String(provider.id || '').toLowerCase())) {
            editor.remove(provider.id)
          }
        }
      }
      if (!gateway) return
      const {catalog, apiKey, models, disableTimeouts} = gateway
      const settings = {provider: 'llm', baseURL: catalog.gateway_url, apiKey}
      if (disableTimeouts) {
        settings.timeout = false
        settings.headerTimeout = false
        settings.chunkTimeout = false
      }
      editor.add({
        info: {
          id: 'llm',
          name: process.env.OPENCODE_HARNESS_ENDPOINT_NAME || 'Local Endpoint',
          activation: 'enabled',
          package: '@opencode/ai/providers/openai-compatible',
          settings,
        },
        models,
      })
    })
    return () => registration.dispose()
  },
}

async function loadGateway(context) {
  let catalog
  if (context.options?.catalogFile) {
    catalog = JSON.parse(await readFile(context.options.catalogFile, 'utf8'))
  } else {
    const bin = process.env.OPENCODE_HARNESS_BIN || 'opencode'
    const args = ['catalog']
    if (!process.env.LLM_PICKED_MODEL) args.push('--refresh')
    const {stdout} = await execute(bin, args, {
      env: process.env,
      timeout: 30000,
      maxBuffer: 8 * 1024 * 1024,
    })
    catalog = JSON.parse(stdout)
  }
  if (catalog.gateway_status !== 'ready') throw new Error('Endpoint is unavailable')
  const apiKey = process.env.LLM_GATEWAY_API_KEY || 'local-no-key'
  const disableTimeouts = process.env.OPENCODE_HARNESS_DISABLE_TIMEOUTS !== '0'
  const allowChatTemplate = process.env.OPENCODE_HARNESS_REASONING_TRANSPORT !== 'none'
    && process.env.OPENCODE_HARNESS_REASONING_TRANSPORT !== 'openai-effort'

  const models = (catalog.models || [])
    .filter(m => m.available !== false && (m.kind || 'generation') === 'generation')
    .map(m => {
      const variants = []
      for (const [effort, option] of Object.entries(m.reasoning?.options || {})) {
        if (allowChatTemplate && option?.chat_template_kwargs) {
          variants.push({id: effort, body: {chat_template_kwargs: option.chat_template_kwargs}})
        } else {
          variants.push({id: effort, body: {reasoning_effort: effort}})
        }
      }
      const modalities = Array.isArray(m.input_modalities)
        ? m.input_modalities.filter(x => ['text', 'image', 'pdf'].includes(x))
        : ['text']
      return {
        id: m.id,
        modelID: m.id,
        providerID: 'llm',
        name: m.id,
        capabilities: {
          tools: true,
          input: modalities.length ? modalities : ['text'],
          output: ['text'],
        },
        limit: {context: m.context_window || 131072, output: m.max_output_tokens || 16384},
        time: {released: 0},
        cost: [],
        status: 'active',
        enabled: true,
        variants,
      }
    })
  return {catalog, apiKey, models, disableTimeouts}
}
