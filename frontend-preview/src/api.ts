import type { Person, Tenant, Charge, MissionReport } from './domain'

export interface Session { platformAdmin?: boolean; workspaces: { id: string; name: string; personId: string }[] }
export interface CreditSummary { charged: Charge; used: number; committed: number; available: number; agentSpend: { name: string; total: number }[] }
export interface View { tenant: Tenant; person: Person; revision: number; missionReports?: MissionReport[]; creditSummary?: CreditSummary }
export interface Mutation<T> { result: T; view: View }

export class ApiError extends Error {
  constructor(readonly status: number, message: string) { super(message) }
}

export async function api<T>(path: string, body?: object, signal?: AbortSignal): Promise<T> {
  const binary = body instanceof FormData || body instanceof Blob
  let response: Response
  try {
    response = await fetch('/api' + path, {
      method: body === undefined ? 'GET' : 'POST',
      credentials: 'same-origin',
      cache: 'no-store',
      signal,
      headers: body !== undefined && !binary ? { 'Content-Type': 'application/json' } : undefined,
      body: body === undefined ? undefined : binary ? body : JSON.stringify(body),
    })
  } catch (error) {
    if (signal?.aborted) throw error
    throw new ApiError(0, 'The connection was interrupted. Check your connection and try again.')
  }
  const data = await response.json().catch(() => undefined)
  if (!response.ok) throw new ApiError(response.status, data?.error ?? 'The workspace server could not complete this request.')
  if (data === undefined) throw new ApiError(503, 'Open the workspace server on port 4181 to connect to your workspace.')
  return data as T
}
