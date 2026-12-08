import type heroPortraits from '../../alpha-server/hero-portraits.json'

export type Role = 'Owner' | 'Builder' | 'Member' | 'Partner'
export type TemplateId = 'sales' | 'recruiter' | 'qa' | 'blank'
export type Provider = 'managed' | 'openai'
export type Art = keyof typeof heroPortraits
export type PlanId = 'Starter' | 'Growth' | 'Scale'

export interface Person {
  id: string; name: string; email: string; role: Role; color: string; invited?: boolean
}

export interface CatalogSelection { toolkit: string; kind: 'tools' | 'triggers'; slug: string; name: string }
export interface SshGrant { sourceId: string; storageId: string }
export interface AgentConfig {
  sshBackup?: SshGrant
  catalogSelections?: CatalogSelection[]
  name: string; job: string; instructions: string; template: TemplateId; art: Art;
  connectionId: string; allowDraft: boolean; chatIds: string[]; reviewerIds: string[];
  perRun: number; monthly: number; dailyReplies: number; provider: Provider
}

export interface Agent {
  customPortrait?: string
  liveAppReads?: string[]
  id: string; state: 'Draft' | 'Active' | 'Paused'; draft: AgentConfig; currentVersion: number;
  versions: { number: number; at: string; config: AgentConfig }[]
  trigger: { enabled: boolean; lastEvent?: string }
}

export interface Connection {
  id: string; app: 'Gmail' | 'Candidate tracker'; account: string; status: 'Connected' | 'Revoked'; checkedAt?: string
}

export interface Citation { sourceId: string; excerpt: string }
export interface ChatAttachment { id: string; name: string; size: number; kind: 'input' | 'result' }
export interface Message {
  id: string; author: 'person' | 'agent'; personId?: string; text: string; citations?: Citation[]; runId?: string
  requestId?: string; attachments?: ChatAttachment[]
}

export interface Charge { llm: number; tools: number; execution: number }
export type RunStatus = 'Completed' | 'Needs review' | 'Cancelled' | 'Declined' | 'Blocked' | 'Uncertain' | 'Failed' | 'Running'
export interface AnalysisStep {
  tool: string; status: string; elapsedMs: number; startedAt?: string; logId?: string; files?: string[]; fileIds?: string[]; resultFile?: ChatAttachment
  modelCredits?: number
  appPrice?: AnalysisStep['sandboxPrice']
  sandboxPrice?: { version: string; executed: boolean; retailMicrousd: number; retailMicrousdPerCredit: number; icypeas?: {retailHundredthsMicrousd:number; hundredthsPerResult:number; results:number} }
}
export function usageCredits(amount: number) {
  if (amount > 0 && amount < 0.001) return '<0.001'
  return amount.toLocaleString('en-US', { minimumFractionDigits: 3, maximumFractionDigits: 3 })
}
export function toolCredits(price: NonNullable<AnalysisStep['appPrice']>) {
  const usage = price.icypeas
  const retail = usage ? usage.retailHundredthsMicrousd / 100 : price.retailMicrousd
  return retail / price.retailMicrousdPerCredit
}
export function sandboxCredits(steps: AnalysisStep[] = []) {
  return steps.reduce((sum, step) => {
    const price = step.sandboxPrice ?? step.appPrice
    return price?.executed ? sum + toolCredits(price) : sum
  }, 0)
}
export interface MissionReport {
  runId: string; createdAt: string; agentName: string; title: string; outcome: string; impact: string; nextAction?: string
}

export interface Run {
  citedSourceIds?: string[]; analysisSteps?: AnalysisStep[]
  id: string; agentId: string; version: number; title: string; kind: 'Chat' | 'Manual' | 'Incoming email' | 'Scheduled';
  at: string; by: string; status: RunStatus; provider: Provider; quote: Charge; charge: Charge; hold: number;
  note: string; transport?: string; modelUsage?: { reasoningEffort?: string; reasoningTokens?: number; inputTokens: number; outputTokens: number; lowerApplicableRate?: boolean }; eventId?: string; approvalId?: string; shared?: boolean
}

export interface Approval {
  kind?: 'decision' | 'captureEmail'; canReview?: boolean;
  id: string; runId: string; agentId: string; connectionId: string; recipient: string; sender: string;
  subject: string; body: string; context: string; citations: Citation[]; reviewers: string[];
  status: 'Pending' | 'Approved' | 'Declined' | 'Cancelled'; revision: number;
  reviewedBy?: string; reviewedAt?: string; receipt?: string
}

export interface Tenant {
  id: string; name: string; workspaceEmail: string; timezone: string; people: Person[];
  agentList: Agent[]; connections: Connection[]; approvals: Approval[]; runs: Run[];
  chats: Record<string, Message[]>; chatSessions?: Record<string, string>;
  providerDefault: Provider; providerLinks: Partial<Record<Exclude<Provider, 'managed'>, 'Connected' | 'Needs reconnect'>>;
  notifications: Record<string, { approvals: boolean; blocked: boolean; digest: boolean }>;
  plan: PlanId; funded: number; openingCharges: Charge; periodStart: string; periodEnd: string;
  billingRequests: { id: string; kind: 'Funding' | 'Plan'; detail: string; by: string; at: string }[];
  suppression: string[];
  managedMode: 'test' | 'live' | 'unconfigured'; openAiMode?: 'test' | 'live'; composioAvailable?: boolean; composioStatus?: string;
}

export const plans = [
  { id: 'Starter', price: 99, credits: 300, users: 10, description: 'For a small team running its first workflow.' },
  { id: 'Growth', price: 399, credits: 1200, users: 30, description: 'For teams running several agents every week.' },
  { id: 'Scale', price: 1299, credits: 4000, users: 100, description: 'For larger teams with higher usage. Capacity review applies.' },
] as const

export const providerNames: Record<Provider, string> = { managed: 'Sydekyks Managed AI', openai: 'OpenAI' }
export const noCharge: Charge = { llm: 0, tools: 0, execution: 0 }
export const managedChatEstimate = 28

// All three fields use hundredths of a Credit. The execution minimum applies to the whole run.
export function runCharge(llm: number, tools: number): Charge {
  return { llm, tools, execution: llm + tools === 0 ? 1 : 0 }
}

export const total = (charge: Charge) => charge.llm + charge.tools + charge.execution
export const credits = (units: number) => new Intl.NumberFormat('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 }).format(units / 100)
export const now = () => new Date().toISOString()
export const uid = () => crypto.randomUUID()
export const date = (value: string) => new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' }).format(new Date(value))
export const time = (value: string, zone = 'Europe/Paris') => new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', timeZone: zone }).format(new Date(value))

export const templates: Record<TemplateId, { title: string; name: string; job: string; description: string; instructions: string; art: Art; color: string; sample: string }> = {
  sales: {
    title: 'Sales', name: 'Atlas', job: 'Inbound sales assistant', art: 'atlas', color: 'orange',
    description: 'Turn eligible inbound inquiries into replies a teammate can approve.',
    instructions: 'Read eligible inbound inquiries. Use any sales guidance supplied for the task to identify the next step. Draft a concise reply. Ask a teammate to approve every external email.',
    sample: 'How should we reply to Juniper Studio’s onboarding inquiry?',
  },
  recruiter: {
    title: 'Recruiter', name: 'Flux', job: 'Recruiting assistant', art: 'flux', color: 'violet',
    description: 'Pull résumé evidence against a role brief and draft candidate follow-ups.',
    instructions: 'Compare the candidate’s supplied evidence with the role brief. Identify missing information and cite examples. Leave screening decisions to the recruiting team.',
    sample: 'Review Elise Tan’s interview notes against the role brief.',
  },
  qa: {
    title: 'English call QA', name: 'Moxie', job: 'English call QA reviewer', art: 'moxie', color: 'teal',
    description: 'Turn call transcripts into cited examples and practical coaching notes.',
    instructions: 'Use authorized transcripts and the coaching rubric to review clarity, grammar and issue resolution. Cite lines and suggest coaching. Pronunciation requires audio and is out of scope.',
    sample: 'Review the support transcript for clarity and issue resolution.',
  },
  blank: {
    title: 'Start from blank', name: '', job: '', art: 'rivet', color: 'blue',
    description: 'Give a teammate a custom job, instructions, tools, and limits.',
    instructions: '', sample: 'Explain how you would approach the task in your job instructions.',
  },
}

export function balance(tenant: Tenant) {
  const charged = tenant.runs.reduce((sum, run) => ({
    llm: sum.llm + run.charge.llm, tools: sum.tools + run.charge.tools, execution: sum.execution + run.charge.execution,
  }), { ...tenant.openingCharges })
  const used = total(charged)
  const committed = tenant.runs.reduce((sum, run) => sum + run.hold, 0)
  return { charged, used, committed, available: tenant.funded - used - committed }
}

export function current(agent: Agent) {
  return agent.versions.find(version => version.number === agent.currentVersion)?.config ?? agent.draft
}

export function canEdit(person: Person, agent?: Agent) {
  return person.role === 'Owner' || (person.role === 'Builder' && (!agent || current(agent).chatIds.includes(person.id)))
}

export const canConnect = (person: Person) => person.role === 'Owner' || person.role === 'Partner'
export const canChat = (person: Person, agent: Agent) => person.role === 'Owner' || (person.role !== 'Partner' && current(agent).chatIds.includes(person.id))
export const visibleAgents = (tenant: Tenant, person: Person) => tenant.agentList.filter(agent => canChat(person, agent) || person.role === 'Partner')

export function canReview(tenant: Tenant, person: Person, approval: Approval) {
  if (approval.canReview !== undefined) return approval.canReview
  const agent = tenant.agentList.find(item => item.id === approval.agentId)
  return person.role !== 'Partner' && approval.reviewers.includes(person.id) &&
    Boolean(agent && current(agent).reviewerIds.includes(person.id))
}

export function visibleApprovals(tenant: Tenant, person: Person) {
  return tenant.approvals.filter(approval => person.role === 'Owner' || canReview(tenant, person, approval))
}

export function visibleRuns(tenant: Tenant, person: Person) {
  const accessibleAgents = new Set(visibleAgents(tenant, person).map(agent => agent.id))
  const reviewRuns = new Set(visibleApprovals(tenant, person).map(approval => approval.runId))
  return tenant.runs.filter(run => {
    if (run.kind === 'Chat' && !run.shared && run.by !== person.id) return false
    return person.role === 'Owner' || reviewRuns.has(run.id) ||
      (accessibleAgents.has(run.agentId) && (person.role === 'Builder' || run.by === person.id || run.shared))
  })
}

export function providerNeedsReconnect(tenant: Tenant, agent: Agent) {
  const provider = current(agent).provider
  return provider !== 'managed' && tenant.providerLinks[provider] !== 'Connected'
}

export const chatKey = (agentId: string, personId: string) => agentId + '/' + personId
export const amountToUnits = (value: string) => /^\d{1,6}(?:\.\d{1,2})?$/.test(value.trim()) ? Math.round(Number(value) * 100) : 0
