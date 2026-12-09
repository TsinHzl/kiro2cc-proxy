// Copyright (c) 2026 Harllan He. Licensed under MIT.
import assert from 'node:assert/strict'
import test from 'node:test'

const { inferAuthMethod, isExternalIdpAuthHint } = await import('../src/lib/import-auth.ts')

test('显式 external_idp 及常见别名归一为 external_idp', () => {
  for (const authMethod of ['external_idp', 'AzureAD', 'EntraID', 'external-idp', 'azure_ad']) {
    assert.equal(inferAuthMethod({ authMethod }), 'external_idp', authMethod)
    assert.equal(isExternalIdpAuthHint(authMethod), true, authMethod)
  }
})

test('显式 idc / BuilderId / IAM 归一为 idc', () => {
  for (const authMethod of ['idc', 'IDC', 'builder-id', 'builder_id', 'iam']) {
    assert.equal(inferAuthMethod({ authMethod }), 'idc', authMethod)
  }
})

test('显式 social 保留旧行为：clientId + clientSecret 仍按 idc', () => {
  assert.equal(
    inferAuthMethod({
      authMethod: 'social',
      clientId: 'client-id',
      clientSecret: 'client-secret',
    }),
    'idc'
  )
})

test('显式 social + public client 字段识别为 external_idp', () => {
  assert.equal(
    inferAuthMethod({
      authMethod: 'social',
      clientId: 'aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee',
      tokenEndpoint: 'https://login.microsoftonline.com/t/oauth2/v2.0/token',
    }),
    'external_idp'
  )
  assert.equal(
    inferAuthMethod({
      authMethod: 'social',
      clientId: 'aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee',
      issuerUrl: 'https://login.microsoftonline.com/t/v2.0',
    }),
    'external_idp'
  )
})

test('显式 social 且无 clientSecret / endpoint 时保持 social', () => {
  assert.equal(inferAuthMethod({ authMethod: 'social', clientId: 'client-id' }), 'social')
  assert.equal(inferAuthMethod({ authMethod: 'social' }), 'social')
})

test('未声明 authMethod 时按字段推断', () => {
  assert.equal(
    inferAuthMethod({
      clientId: 'client-id',
      clientSecret: 'client-secret',
    }),
    'idc'
  )
  assert.equal(
    inferAuthMethod({
      clientId: 'aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee',
      tokenEndpoint: 'https://login.microsoftonline.com/t/oauth2/v2.0/token',
    }),
    'external_idp'
  )
  assert.equal(
    inferAuthMethod({
      clientId: 'aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee',
      issuerUrl: 'https://login.microsoftonline.com/t/v2.0',
    }),
    'external_idp'
  )
  assert.equal(inferAuthMethod({}), 'social')
})

test('空白字段视为未提供', () => {
  assert.equal(
    inferAuthMethod({
      authMethod: '  ',
      clientId: '  ',
      clientSecret: '  ',
      tokenEndpoint: '  ',
      issuerUrl: '  ',
    }),
    'social'
  )
  assert.equal(
    inferAuthMethod({
      clientId: '  client-id  ',
      tokenEndpoint: '  https://login.microsoftonline.com/t/oauth2/v2.0/token  ',
    }),
    'external_idp'
  )
  assert.equal(isExternalIdpAuthHint('  AzureAD  '), true)
  assert.equal(isExternalIdpAuthHint('social'), false)
  assert.equal(isExternalIdpAuthHint(undefined), false)
})
