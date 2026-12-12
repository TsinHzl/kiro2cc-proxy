// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'

const {
  CODEX_MODEL,
  buildClaudeCodeSettings,
  buildClaudeCodeShell,
  buildCodexConfig,
  buildCodexShell,
  buildOpencodeConfig,
} = await import('../src/lib/client-config.ts')

const BASE = 'https://example.com/'
const KEY = 'sk-abc123'

test('Claude Code 终端片段按平台使用对应语法，并归一末尾斜杠', () => {
  const unix = buildClaudeCodeShell(BASE, KEY, 'unix')
  assert.match(unix, /^export ANTHROPIC_BASE_URL="https:\/\/example\.com"$/m)
  assert.match(unix, /^export ANTHROPIC_AUTH_TOKEN="sk-abc123"$/m)
  assert.match(unix, /^export CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1"$/m)

  const cmd = buildClaudeCodeShell(BASE, KEY, 'windows-cmd')
  assert.match(cmd, /^set ANTHROPIC_BASE_URL=https:\/\/example\.com$/m)
  assert.match(cmd, /^set ANTHROPIC_AUTH_TOKEN=sk-abc123$/m)

  const pwsh = buildClaudeCodeShell(BASE, KEY, 'powershell')
  assert.match(pwsh, /^\$env:ANTHROPIC_BASE_URL="https:\/\/example\.com"$/m)
})

test('Claude Code settings.json 可解析，且密钥特殊字符不破坏 JSON', () => {
  const settings = JSON.parse(buildClaudeCodeSettings(BASE, KEY))
  assert.ok(!('$schema' in settings))
  assert.equal(settings.env.ANTHROPIC_BASE_URL, 'https://example.com')
  assert.equal(settings.env.ANTHROPIC_AUTH_TOKEN, KEY)
  assert.equal(settings.env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC, '1')

  const tricky = 'sk-a"b\\c'
  assert.equal(JSON.parse(buildClaudeCodeSettings(BASE, tricky)).env.ANTHROPIC_AUTH_TOKEN, tricky)
})

test('Codex 配置含完整模板字段，且密钥只经环境变量注入', () => {
  const toml = buildCodexConfig(BASE)
  assert.ok(toml.includes(`model = "${CODEX_MODEL}"`))
  assert.ok(toml.includes('base_url = "https://example.com/v1"'))
  assert.ok(toml.includes('model_catalog_url = "https://example.com/v1/models"'))
  assert.ok(toml.includes('env_key = "KIRO_API_KEY"'))
  assert.ok(toml.includes('wire_api = "responses"'))
  assert.ok(toml.includes('requires_openai_auth = false'))
  assert.ok(toml.includes('supports_websockets = false'))
  assert.ok(toml.includes('api_key_model_discovery = true'))
  assert.ok(!toml.includes('sk-'), 'API key must not be embedded in config.toml')

  assert.equal(buildCodexShell(KEY, 'unix'), 'export KIRO_API_KEY="sk-abc123"')
  assert.equal(buildCodexShell(KEY, 'windows'), '$env:KIRO_API_KEY="sk-abc123"')
})

test('OpenCode 配置动态生成模型清单并剔除 auto，空清单回退单个模型', () => {
  const models = [
    { id: 'auto', display_name: 'Auto' },
    { id: 'gpt-5.6-terra', display_name: 'GPT-5.6 Terra' },
  ]
  const cfg = JSON.parse(buildOpencodeConfig(BASE, KEY, models))
  assert.equal(cfg.provider.openai.options.baseURL, 'https://example.com/v1')
  assert.equal(cfg.provider.openai.options.apiKey, KEY)
  assert.deepEqual(Object.keys(cfg.provider.openai.models), ['gpt-5.6-terra'])
  assert.deepEqual(cfg.provider.openai.models['gpt-5.6-terra'], { name: 'GPT-5.6 Terra' })

  const fallback = JSON.parse(buildOpencodeConfig(BASE, KEY, []))
  assert.deepEqual(Object.keys(fallback.provider.openai.models), [CODEX_MODEL])
})
