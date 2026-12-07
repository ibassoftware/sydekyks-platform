import { useCallback, useEffect, useRef, useState } from 'react'
import { Bookmark, ChevronDown, Download, FileText, Paperclip, RotateCcw } from 'lucide-react'
import { api, ApiError } from './api'
import { prepareChatUpload } from './chatUpload'
import { time, type ChatAttachment } from './domain'
import { IconButton, Notice } from './ui'

export interface ChatFile extends ChatAttachment {
  createdAt?: string
  expiresAt: string
  saved?: boolean
  sha256?: string | null
}

interface FileList {
  enabled: boolean
  canSave?: boolean
  files: ChatFile[]
}

type Props = {
  workspace: string
  agent: string
  timezone?: string
  disabled: boolean
  refreshKey: number
  onUpload: (file: ChatAttachment) => void
}

function fileSize(bytes: number) {
  if (bytes < 1024) return bytes + ' B'
  if (bytes < 1024 * 1024) return Math.ceil(bytes / 1024) + ' KB'
  return (bytes / (1024 * 1024)).toFixed(1) + ' MB'
}

async function digestFile(file: Blob) {
  const digest = await crypto.subtle.digest('SHA-256', await file.arrayBuffer())
  return Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('')
}

function transferUrl(value: string) {
  const url = new URL(value, location.origin)
  if (url.username || url.password || (url.protocol !== 'https:' && url.origin !== location.origin)) {
    throw new Error('The storage service returned an invalid file link.')
  }
  return url
}

export function useChatFiles({ workspace, agent, timezone, disabled, refreshKey, onUpload }: Props) {
  const base = '/workspaces/' + encodeURIComponent(workspace) + '/agents/' + encodeURIComponent(agent) + '/analysis'
  const [list, setList] = useState<FileList & { revision: number }>()
  const [refreshing, setRefreshing] = useState(false)
  const [listError, setListError] = useState('')
  const [error, setError] = useState('')
  const [progress, setProgress] = useState('')
  const [busy, setBusy] = useState(false)
  const [uploading, setUploading] = useState(false)
  const [dragging, setDragging] = useState(false)
  const formRef = useRef<HTMLFormElement>(null)
  const picker = useRef<HTMLInputElement>(null)
  const loading = useRef<AbortController | undefined>(undefined)
  const transfer = useRef<AbortController | undefined>(undefined)
  const pending = useRef<{ file: File; confirmId?: string } | undefined>(undefined)

  const refresh = useCallback(async () => {
    if (!workspace || !agent) return
    loading.current?.abort()
    const controller = new AbortController()
    loading.current = controller
    setListError('')
    setRefreshing(true)
    try {
      const next = await api<FileList>(base + '/files', undefined, controller.signal)
      if (!controller.signal.aborted) {
        setList({ ...next, revision: refreshKey })
      }
    } catch (cause) {
      if (!controller.signal.aborted) setListError(cause instanceof Error ? cause.message : 'Could not load chat files.')
    } finally {
      if (!controller.signal.aborted) setRefreshing(false)
    }
  }, [workspace, agent, base, refreshKey])

  useEffect(() => {
    void refresh()
    return () => loading.current?.abort()
  }, [refresh])
  useEffect(() => () => transfer.current?.abort(), [])

  async function perform(operation: (signal: AbortSignal) => Promise<void>, isUpload = false) {
    if (transfer.current) return
    const controller = new AbortController()
    transfer.current = controller
    setBusy(true)
    setError('')
    setUploading(isUpload)
    try {
      await operation(controller.signal)
    } catch (cause) {
      if (!controller.signal.aborted) setError(cause instanceof Error ? cause.message : 'The file request failed.')
    } finally {
      transfer.current = undefined
      if (!controller.signal.aborted) {
        setBusy(false)
        setProgress('')
        setUploading(false)
      }
    }
  }

  function upload() {
    const item = pending.current
    if (!item) return
    void perform(async signal => {
      if (!item.confirmId) {
        try {
          item.file = await prepareChatUpload(item.file)
        } catch (cause) {
          pending.current = undefined
          throw cause
        }
        setProgress('Uploading ' + item.file.name + '…')
        const sha256 = await digestFile(item.file)
        const grant = await api<{ id: string; uploadUrl: string }>(base + '/upload', {
          name: item.file.name, size: item.file.size, sha256,
        }, signal)
        const signed = transferUrl(grant.uploadUrl)
        let uploaded: Response
        try {
          uploaded = await fetch(signed, {
            method: 'PUT', body: item.file, signal, credentials: 'omit', referrerPolicy: 'no-referrer', redirect: 'error',
          })
        } catch (cause) {
          if (signal.aborted || !(cause instanceof TypeError)) throw cause
          uploaded = await fetch('/api' + base + '/files/' + encodeURIComponent(grant.id) + '/content', {
            method: 'PUT', body: item.file, signal, credentials: 'same-origin', redirect: 'error',
          })
        }
        if (!uploaded.ok) throw new Error('The storage service could not accept this upload.')
        item.confirmId = grant.id
      }
      setProgress('Confirming ' + item.file.name + '…')
      const confirmed = await api<{id: string}>(base + '/files/' + encodeURIComponent(item.confirmId) + '/confirm', {}, signal)
      if (signal.aborted) return
      if (confirmed.id !== item.confirmId) throw new Error('The file confirmation did not match. Retry the upload.')
      pending.current = undefined
      onUpload({ id: confirmed.id, name: item.file.name, size: item.file.size, kind: 'input' })
      await refresh()
    }, true)
  }

  function download(file: ChatFile) {
    void perform(async signal => {
      setProgress('Downloading ' + file.name + '…')
      const filePath = base + '/files/' + encodeURIComponent(file.id)
      let sha256 = file.sha256
      let response: Response | undefined
      try {
        const grant = await api<{ url: string; sha256?: string | null }>(filePath + '/download', undefined, signal)
        sha256 = grant.sha256 ?? sha256
        const direct = await fetch(transferUrl(grant.url), { signal, credentials: 'same-origin', referrerPolicy: 'no-referrer', redirect: 'error' })
        if (direct.ok) response = direct
      } catch (cause) {
        const interrupted = cause instanceof TypeError || cause instanceof ApiError && (cause.status === 0 || cause.status >= 500)
        if (signal.aborted || !interrupted) throw cause
      }
      response ??= await fetch('/api' + filePath + '/content', {signal, credentials:'same-origin', redirect:'error'})
      if (!response.ok) throw new Error('This file could not be downloaded. Refresh the file list and try again.')
      const blob = await response.blob()
      if (sha256 && await digestFile(blob) !== sha256) {
        throw new Error('The downloaded file no longer matches the verified upload. Attach the original again.')
      }
      const url = URL.createObjectURL(blob)
      const anchor = document.createElement('a')
      anchor.href = url
      anchor.download = file.name
      anchor.click()
      window.setTimeout(() => URL.revokeObjectURL(url), 1000)
    })
  }

  function keepFile(file: ChatFile, action: 'save' | 'restore') {
    void perform(async signal => {
      setProgress((action === 'save' ? 'Saving ' : 'Restoring ') + file.name + '…')
      await api(base + '/files/' + encodeURIComponent(file.id) + '/' + action, {}, signal)
      await refresh()
    })
  }

  function choose(file: File) {
    if (!list?.enabled || disabled || transfer.current) return
    pending.current = { file }
    upload()
  }

  // The whole composer accepts a dropped file, including its text field.
  const chooseRef = useRef(choose)
  useEffect(() => { chooseRef.current = choose })
  useEffect(() => {
    const form = formRef.current
    if (!form) return
    const available = list?.enabled && !disabled && !busy
    let depth = 0
    const filesOnly = (event: DragEvent) => event.dataTransfer?.types.includes('Files')
    const enter = (event: DragEvent) => {
      if (filesOnly(event)) { event.preventDefault(); depth++; if (available) setDragging(true) }
    }
    const over = (event: DragEvent) => { if (filesOnly(event)) event.preventDefault() }
    const leave = () => { depth = Math.max(0, depth - 1); if (!depth) setDragging(false) }
    const drop = (event: DragEvent) => {
      if (!filesOnly(event)) return
      event.preventDefault()
      depth = 0
      setDragging(false)
      if (!available) return
      const dropped = event.dataTransfer?.files
      if (dropped?.length === 1) chooseRef.current(dropped[0])
      else setError('Attach one file at a time.')
    }
    form.addEventListener('dragenter', enter)
    form.addEventListener('dragover', over)
    form.addEventListener('dragleave', leave)
    form.addEventListener('drop', drop)
    return () => {
      form.removeEventListener('dragenter', enter)
      form.removeEventListener('dragover', over)
      form.removeEventListener('dragleave', leave)
      form.removeEventListener('drop', drop)
    }
  }, [list?.enabled, disabled, busy])

  const files = list?.files ?? []
  const byId = new Map(files.map(file => [file.id, file]))
  const attach = list?.enabled !== false && <>
    <IconButton label="Attach file" className="composer-attach" disabled={!list?.enabled || disabled || busy} onClick={() => picker.current?.click()}>
      <Paperclip size={19} aria-hidden="true"/>
    </IconButton>
    <input hidden type="file" aria-label="Choose a file for this chat" ref={picker} onChange={event => {
      const file = event.currentTarget.files?.[0]
      event.currentTarget.value = ''
      if (file) choose(file)
    }}/>
  </>

  const feedback = <>
    {progress && <span role="status" className="file-progress">{progress}</span>}
    {listError && <Notice tone="red">{listError} <button type="button" className="text-button" onClick={refresh}>Reload files</button></Notice>}
    {error && <Notice tone="red">{error} {pending.current && <button type="button" className="text-button" disabled={disabled || busy} onClick={upload}>Retry upload</button>}</Notice>}
  </>

  function cards(attachments: ChatAttachment[]) {
    if (!attachments.length) return null
    return <ul className="message-files" aria-label="Attachments">
      {attachments.map(attachment => {
        const file = byId.get(attachment.id)
        const expired = Boolean(file && Date.parse(file.expiresAt) <= Date.now())
        const canDownload = file && (!expired || file.saved)
        let availability: string
        if (!file) {
          if (listError) availability = 'Availability unknown'
          else if (refreshing || !list || list.revision !== refreshKey) availability = 'Checking availability…'
          else availability = 'Expired'
        } else if (file.saved) {
          availability = expired ? 'Saved · Restore to use in chat' : 'Saved to workspace'
        } else {
          availability = expired ? 'Expired' : 'Expires ' + time(file.expiresAt, timezone)
        }
        return <li className="message-file" key={attachment.id}>
          <button type="button" className="message-file-download" aria-label={'Download ' + attachment.name}
            title={'Download ' + attachment.name} disabled={busy || !canDownload} onClick={() => file && download(file)}>
            <FileText size={20} aria-hidden="true"/>
            <span className="chat-file-description"><strong>{attachment.name}</strong><small>{fileSize(attachment.size)} · {availability}</small></span>
            <Download size={16} aria-hidden="true"/>
          </button>
          {file && list?.canSave && !file.saved && !expired && <IconButton label={'Save ' + file.name + ' to workspace'} disabled={busy} onClick={() => keepFile(file, 'save')}><Bookmark size={16}/></IconButton>}
          {file?.saved && expired && <IconButton label={'Restore ' + file.name + ' for analysis'} disabled={busy || disabled} onClick={() => keepFile(file, 'restore')}><RotateCcw size={16}/></IconButton>}
        </li>
      })}
    </ul>
  }

  function library(unlinkedFiles: ChatFile[]) {
    if (!unlinkedFiles.length) return null
    return <details className="chat-file-library">
      <summary>Other files in chat ({unlinkedFiles.length})<ChevronDown size={14} aria-hidden="true"/></summary>
      {cards(unlinkedFiles)}
    </details>
  }

  return { files, enabled: Boolean(list?.enabled), busy, uploading, formRef, dragging, attach, feedback, cards, library }
}
