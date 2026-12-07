import { useRef, useState } from 'react'

const tabPrefix = 'sydekyks-alpha:'

export function readTabData<T>(key: string): T | undefined {
  try {
    const value = window.sessionStorage.getItem(tabPrefix + key)
    return value ? JSON.parse(value) as T : undefined
  } catch { return undefined }
}

export function writeTabData<T>(key: string, value?: T) {
  try {
    if (value === undefined) window.sessionStorage.removeItem(tabPrefix + key)
    else window.sessionStorage.setItem(tabPrefix + key, JSON.stringify(value))
  } catch { /* The editor still works when browser storage is unavailable. */ }
}

export function clearTabData() {
  try {
    for (let index = window.sessionStorage.length - 1; index >= 0; index--) {
      const key = window.sessionStorage.key(index)
      if (key?.startsWith(tabPrefix)) window.sessionStorage.removeItem(key)
    }
  } catch { /* Browser storage can be disabled. */ }
}

export function useSingleFlight() {
  const inFlight = useRef(false)
  const [busy, setBusy] = useState(false)
  const run = async <T,>(operation: () => Promise<T>) => {
    if (inFlight.current) return
    inFlight.current = true
    setBusy(true)
    try {
      return await operation()
    } finally {
      inFlight.current = false
      setBusy(false)
    }
  }
  return { busy, run }
}
