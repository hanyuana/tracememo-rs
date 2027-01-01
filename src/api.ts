import { invoke } from '@tauri-apps/api/core'

export interface WechatAccountCandidate {
  id: string
  accountRoot: string
  directoryName: string
  wxid?: string
  nickname?: string
  avatar?: string
  hasSavedDbKey: boolean
  hasSessionDb: boolean
}

export interface DiscoveryResponse {
  roots: string[]
  accounts: WechatAccountCandidate[]
}

export interface DbConnectionStatus {
  connected: boolean
  demoMode: boolean
  accountRoot?: string
  wxid?: string
  nickname?: string
  sessionCount: number
  messageHint: string
}

export interface KeyExtractOutcome {
  success: boolean
  keySaved: boolean
  pid?: number
  message: string
  logs: string[]
}

export interface SessionSummary {
  username: string
  displayName: string
  remark: string
  wechatNickname: string
  wxid: string
  isGroup: boolean
  isMuted: boolean
  lastTimestamp: number
  lastPreview: string
}

export interface ChatMessage {
  localId: number
  serverId?: string
  sessionId: string
  createTime: number
  isSelf: boolean
  messageType: number
  senderId: string
  senderName: string
  rawContent: string
  parsed: { kind: string; text?: string; title?: string; quotedSender?: string; quotedText?: string }
}

export interface EpisodicEvidence {
  chunkId: number
  sessionId: string
  sessionName: string
  startTime: number
  endTime: number
  firstLocalId: number
  lastLocalId: number
  participants: string
  transcript: string
  score: number
}

export interface SemanticFact {
  id: number
  kind: 'personProfile' | 'commitment' | 'decision' | 'importantFact'
  subject: string
  fact: string
  sourceSessionId: string
  sourceSessionName: string
  sourceLocalId: number
  importance: number
  accessCount: number
  pinned: boolean
  updatedAt: number
  effectiveScore: number
}

export interface MagpieStatus {
  installed: boolean
  binaryPath?: string
  running: boolean
  gatewayUrl: string
  models: { id: string; displayName: string; provider: string }[]
  recommendedModel?: string
}

export interface AskWechatResponse {
  answer: string
  modelUsed: string
  autoStartedGateway: boolean
  evidences: EpisodicEvidence[]
  recalledFacts: SemanticFact[]
  newlyExtractedFacts: SemanticFact[]
}

export interface MemoryDashboard {
  ram: {
    processWorkingSetBytes: number
    processPrivateBytes: number
    cacheBudgetBytes: number
    cacheUsedBytes: number
    cachedPageCount: number
    cachedSessionCount: number
    cacheHits: number
    cacheMisses: number
    hitRatePercent: number
    interner: {
      uniqueSymbols: number
      arenaBytes: number
      totalLookups: number
      deduplicatedHits: number
      estimatedSavedBytes: number
    }
  }
  cognitive: {
    workingTurns: number
    workingChars: number
    workingBudgetChars: number
    episodicChunks: number
    indexedMessages: number
    semanticFacts: number
    pinnedFacts: number
  }
  facts: SemanticFact[]
}

export const api = {
  scanAccounts: (customRoot?: string) => invoke<DiscoveryResponse>('scan_wechat_accounts', { customRoot }),
  extractKey: (accountRoot: string) => invoke<KeyExtractOutcome>('extract_wechat_key', { accountRoot }),
  connectAccount: (accountRoot: string, manualHexKey?: string) =>
    invoke<DbConnectionStatus>('connect_wechat_account', { accountRoot, manualHexKey }),
  activateDemo: () => invoke<DbConnectionStatus>('activate_demo_mode'),
  listSessions: () => invoke<SessionSummary[]>('list_sessions'),
  getMessages: (sessionId: string, sessionName: string, limit = 200) =>
    invoke<ChatMessage[]>('get_session_messages', { sessionId, sessionName, limit }),
  indexForMemory: (maxSessions = 40) => invoke<MemoryDashboard['cognitive']>('index_sessions_for_memory', { maxSessions }),
  searchArchive: (query: string) => invoke<EpisodicEvidence[]>('search_chat_archive', { query }),
  getMagpieStatus: () => invoke<MagpieStatus>('get_magpie_status'),
  wakeMagpie: () => invoke<MagpieStatus>('wake_magpie_gateway'),
  askWechat: (question: string, model?: string, extractLongTerm = true) =>
    invoke<AskWechatResponse>('ask_wechat_ai', { question, model, extractLongTerm }),
  getMemoryDashboard: () => invoke<MemoryDashboard>('get_memory_dashboard'),
  updateRamBudget: (budgetMb: number) => invoke<MemoryDashboard['ram']>('update_ram_budget', { budgetMb }),
  trimRamCache: () => invoke<MemoryDashboard['ram']>('trim_ram_cache'),
  togglePinFact: (id: number) => invoke<SemanticFact[]>('toggle_pin_fact', { id }),
  deleteFact: (id: number) => invoke<SemanticFact[]>('delete_memory_fact', { id }),
  clearWorkingMemory: () => invoke<MemoryDashboard['cognitive']>('clear_working_memory'),
}
