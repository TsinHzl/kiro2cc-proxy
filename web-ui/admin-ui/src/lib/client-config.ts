// Copyright (c) 2026 Harllan He. Licensed under MIT.

/**
 * 「使用密钥」弹窗的客户端配置生成器。
 *
 * 纯函数：输入 Base URL / API Key / 模型清单，输出可整段粘贴的终端命令与配置文件。
 * 不访问 DOM 与网络，便于 node:test 直接单测。
 */
import type { ModelItem } from '@/types/api'

/** 写进 Codex config.toml 的模型名；`gpt-5.6-` 前缀在 OpenAI 兼容层原样透传 */
export const CODEX_MODEL = 'gpt-5.6-terra'

const CODEX_MODEL_DISPLAY_NAME = 'GPT-5.6 Terra'

export type ShellPlatform = 'unix' | 'windows-cmd' | 'powershell'

/** 末尾斜杠归一，避免拼出 `https://host//v1` */
function normalizeBaseUrl(baseUrl: string): string {
  return baseUrl.trim().replace(/\/+$/, '')
}

/** 双引号包裹并转义 `"` 与 `\`，防止密钥/地址中的特殊字符截断命令或配置文件 */
function quote(value: string): string {
  return `"${value.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`
}

/** Claude Code —— 终端环境变量（unix / cmd / PowerShell 三套语法） */
export function buildClaudeCodeShell(baseUrl: string, apiKey: string, platform: ShellPlatform): string {
  const entries: [string, string][] = [
    ['ANTHROPIC_BASE_URL', normalizeBaseUrl(baseUrl)],
    ['ANTHROPIC_AUTH_TOKEN', apiKey],
    ['CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC', '1'],
  ]
  if (platform === 'unix') return entries.map(([name, value]) => `export ${name}=${quote(value)}`).join('\n')
  if (platform === 'powershell') return entries.map(([name, value]) => `$env:${name}=${quote(value)}`).join('\n')
  // cmd 的 set 不接受引号，且值到行尾结束
  return entries.map(([name, value]) => `set ${name}=${value}`).join('\n')
}

/** Claude Code —— ~/.claude/settings.json */
export function buildClaudeCodeSettings(baseUrl: string, apiKey: string): string {
  return JSON.stringify(
    {
      $schema: 'https://json.schemastore.org/claude-code-settings.json',
      env: {
        ANTHROPIC_BASE_URL: normalizeBaseUrl(baseUrl),
        ANTHROPIC_AUTH_TOKEN: apiKey,
        CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1',
      },
    },
    null,
    2,
  )
}

/** Codex CLI —— 终端环境变量；config.toml 的 env_key 固定为 KIRO_API_KEY */
export function buildCodexShell(apiKey: string, platform: 'unix' | 'windows'): string {
  return platform === 'unix' ? `export KIRO_API_KEY=${quote(apiKey)}` : `$env:KIRO_API_KEY=${quote(apiKey)}`
}

/** Codex CLI —— ~/.codex/config.toml（远程模型目录 + API Key 发现；密钥只经环境变量注入） */
export function buildCodexConfig(baseUrl: string): string {
  const base = normalizeBaseUrl(baseUrl)
  return [
    '# Codex CLI -> kiro2cc',
    'model_provider = "kiro2cc"',
    `model = ${quote(CODEX_MODEL)}`,
    `review_model = ${quote(CODEX_MODEL)}`,
    '',
    '[model_providers.kiro2cc]',
    'name = "kiro2cc"',
    `base_url = ${quote(`${base}/v1`)}`,
    `model_catalog_url = ${quote(`${base}/v1/models`)}`,
    'env_key = "KIRO_API_KEY"',
    'wire_api = "responses"',
    'requires_openai_auth = false',
    'supports_websockets = false',
    '',
    '[features]',
    'api_key_model_discovery = true',
  ].join('\n')
}

/** OpenCode —— opencode.json；models 来自当前可用模型（剔除 auto 伪模型），空清单回退单个 Codex 模型 */
export function buildOpencodeConfig(baseUrl: string, apiKey: string, models: ModelItem[]): string {
  const entries = models
    .filter((model) => model.id !== 'auto')
    .map((model) => [model.id, { name: model.display_name }] as const)
  const modelEntries =
    entries.length > 0 ? entries : ([[CODEX_MODEL, { name: CODEX_MODEL_DISPLAY_NAME }]] as const)
  return JSON.stringify(
    {
      $schema: 'https://opencode.ai/config.json',
      provider: {
        openai: {
          options: { baseURL: `${normalizeBaseUrl(baseUrl)}/v1`, apiKey },
          models: Object.fromEntries(modelEntries),
        },
      },
    },
    null,
    2,
  )
}
