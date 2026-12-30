// Copyright (c) 2026 Harllan He. Licensed under MIT.
export const API_KEY_STORAGE_KEY = 'adminPsw'

export const storage = {
  getApiKey: () => localStorage.getItem(API_KEY_STORAGE_KEY),
  setApiKey: (key: string) => localStorage.setItem(API_KEY_STORAGE_KEY, key),
  removeApiKey: () => localStorage.removeItem(API_KEY_STORAGE_KEY),
}
