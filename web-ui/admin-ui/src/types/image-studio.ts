// Copyright (c) 2026 Harllan He. Licensed under MIT.

export type ImageJobStatus = 'queued' | 'running' | 'succeeded' | 'failed'

export type ImageMode = 'generate' | 'edit'

export interface JobParams {
  prompt: string
  model: string
  size: string
  quality: string
  outputFormat: string
  background: string
  style: string
}

export interface ImageAsset {
  id: string
  jobId: number
  filename: string
  mimeType: string
  bytes: number
  width: number
  height: number
  model: string
  requestedSize: string
  actualSize: string
  quality: string
  outputFormat: string
  revisedPrompt: string
  createdAt: number
}

export interface ImageJob {
  id: number
  status: ImageJobStatus
  prompt: string
  mode: ImageMode
  params: JobParams
  inputImageCount: number
  templateId: number | null
  errorMessage: string
  warning: string
  durationMs: number
  createdAt: number
  startedAt: number | null
  completedAt: number | null
  assets: ImageAsset[]
}

export interface PromptTemplate {
  id: number
  name: string
  prompt: string
  model: string
  size: string
  quality: string
  outputFormat: string
  background: string
  style: string
  tags: string[]
  favorite: boolean
  usageCount: number
  lastUsedAt: number | null
  createdAt: number
  updatedAt: number
}

export interface TemplateUpsert {
  name?: string
  prompt: string
  model?: string
  size?: string
  quality?: string
  outputFormat?: string
  background?: string
  style?: string
  tags?: string[]
  favorite?: boolean
}

export interface CreateJobRequest {
  prompt: string
  model?: string
  size?: string
  quality?: string
  outputFormat?: string
  background?: string
  style?: string
  templateId?: number
  inputImages?: string[]
}

export interface JobPage {
  jobs: ImageJob[]
  total: number
  page: number
  pageSize: number
}
