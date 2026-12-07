import { createContext, useContext } from 'react'
import type { ApiError, CreditSummary } from './api'
import type { MissionReport, Person, Tenant } from './domain'

export type Route = { workspace: string; page: string; id?: string; tab?: string }
export interface WorkspaceContext {
  route: Route
  reports: MissionReport[]
  tenant: Tenant
  person: Person
  usage?: CreditSummary
  requestError?: { message: string }
  move: (page: string, id?: string, tab?: string) => void
  change: <T = boolean>(payload: object, success?: string, onError?: (error: ApiError) => void) => Promise<T | undefined>
  request: <T = boolean>(suffix: string, payload: object, success?: string, onError?: (error: ApiError) => void) => Promise<T | undefined>
  refresh: () => Promise<boolean>
  notify: (message: string, error?: boolean) => void
}

export const AppContext = createContext<WorkspaceContext | undefined>(undefined)
export function useWorkspace() {
  const context = useContext(AppContext)
  if (!context) throw new Error('Workspace context unavailable.')
  return context
}
