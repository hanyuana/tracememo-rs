import { useEffect, useState } from 'react'
import {
  api,
  AskWechatResponse,
  ChatMessage,
  DbConnectionStatus,
  EpisodicEvidence,
  MagpieStatus,
  MemoryDashboard,
  SessionSummary,
  WechatAccountCandidate,
} from './api'

type TabKey = 'connect' | 'archive' | 'ask' | 'memory'

const fmtMB = (bytes: number) => `${(bytes / 1024 / 1024).toFixed(1)} MB`
const fmtKB = (bytes: number) => `${(bytes / 1024).toFixed(1)} KB`
const fmtTime = (ts: number) => (ts > 0 ? new Date(ts * 1000).toLocaleString('zh-CN') : '')

export default function App() {
  const [tab, setTab] = useState<TabKey>('connect')
  const [busy, setBusy] = useState('')
  const [notice, setNotice] = useState('就绪：可扫描本地微信 4.x 目录或一键载入演练数据')
  const [customRoot, setCustomRoot] = useState('')
  const [accounts, setAccounts] = useState<WechatAccountCandidate[]>([])
  const [conn, setConn] = useState<DbConnectionStatus | null>(null)

  const [sessions, setSessions] = useState<SessionSummary[]>([])
  const [sessionFilter, setSessionFilter] = useState('')
  const [activeSession, setActiveSession] = useState<SessionSummary | null>(null)
  const [messages, setMessages] = useState<ChatMessage[]>([])
  const [searchQuery, setSearchQuery] = useState('')
  const [searchHits, setSearchHits] = useState<EpisodicEvidence[] | null>(null)

  const [magpie, setMagpie] = useState<MagpieStatus | null>(null)
  const [selectedModel, setSelectedModel] = useState('')
  const [question, setQuestion] = useState('')
  const [autoExtract, setAutoExtract] = useState(true)
  const [aiResult, setAiResult] = useState<AskWechatResponse | null>(null)

  const [dashboard, setDashboard] = useState<MemoryDashboard | null>(null)
  const [budgetMb, setBudgetMb] = useState(64)

  const refreshStatusAll = async () => {
    const [mp, mem] = await Promise.all([api.getMagpieStatus(), api.getMemoryDashboard()])
    setMagpie(mp)
    if (!selectedModel && mp.recommendedModel) setSelectedModel(mp.recommendedModel)
    setDashboard(mem)
    setBudgetMb(Math.round(mem.ram.cacheBudgetBytes / 1024 / 1024))
  }

  useEffect(() => {
    void api.scanAccounts().then((res) => setAccounts(res.accounts)).catch(() => {})
    void refreshStatusAll().catch(() => {})
  }, [])

  const loadSessionsAndSelect = async () => {
    const list = await api.listSessions()
    setSessions(list)
    if (list[0]) await pickSession(list[0])
    await refreshStatusAll()
  }

  const pickSession = async (s: SessionSummary) => {
    setActiveSession(s)
    setSearchHits(null)
    const msgs = await api.getMessages(s.username, s.displayName, 250)
    setMessages(msgs)
    setDashboard(await api.getMemoryDashboard())
  }

  const handleDemo = async () => {
    setBusy('demo')
    try {
      const status = await api.activateDemo()
      setConn(status)
      setNotice(status.messageHint)
      await loadSessionsAndSelect()
      setTab('archive')
    } catch (e) {
      setNotice(`载入失败: ${String(e)}`)
    } finally {
      setBusy('')
    }
  }

  const handleExtractAndConnect = async (acc: WechatAccountCandidate) => {
    setBusy(acc.id)
    try {
      if (!acc.hasSavedDbKey) {
        setNotice('正在通过 wx_key.dll 自动捕获微信数据库密钥...')
        const res = await api.extractKey(acc.accountRoot)
        setNotice(res.message)
        if (!res.success) return
      }
      const status = await api.connectAccount(acc.accountRoot)
      setConn(status)
      setNotice(status.messageHint)
      await loadSessionsAndSelect()
      setTab('archive')
    } catch (e) {
      setNotice(`连接失败: ${String(e)}`)
    } finally {
      setBusy('')
    }
  }

  const handleAsk = async () => {
    if (!question.trim()) return
    setBusy('ask')
    try {
      const res = await api.askWechat(question.trim(), selectedModel || undefined, autoExtract)
      setAiResult(res)
      await refreshStatusAll()
    } catch (e) {
      setNotice(`Magpie 问答错误: ${String(e)}`)
    } finally {
      setBusy('')
    }
  }

  const visibleSessions = sessions.filter((s) =>
    `${s.displayName} ${s.remark} ${s.wxid}`.toLowerCase().includes(sessionFilter.toLowerCase())
  )

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <span>TraceMemo-RS</span>
          <span className="badge">Rust</span>
        </div>
        <button className={`nav-btn ${tab === 'connect' ? 'active' : ''}`} onClick={() => setTab('connect')}>
          1. 微信连接与免密
        </button>
        <button className={`nav-btn ${tab === 'archive' ? 'active' : ''}`} onClick={() => setTab('archive')}>
          2. 聊天档案与检索
        </button>
        <button className={`nav-btn ${tab === 'ask' ? 'active' : ''}`} onClick={() => setTab('ask')}>
          3. 问问微信 (Magpie)
        </button>
        <button
          className={`nav-btn ${tab === 'memory' ? 'active' : ''}`}
          onClick={() => {
            setTab('memory')
            void refreshStatusAll()
          }}
        >
          4. 双层内存治理
        </button>

        <div className="status-box">
          <div>
            <strong>数据库：</strong>
            {conn?.connected ? (conn.demoMode ? '演练模式' : conn.wxid) : '未连接'}
          </div>
          <div>
            <strong>Magpie：</strong>
            {magpie?.running ? `运行中 (${magpie.models.length} 模型)` : magpie?.installed ? '已安装 (按需唤醒)' : '未安装'}
          </div>
          {dashboard && (
            <div>
              <strong>进程内存：</strong>
              {fmtMB(dashboard.ram.processWorkingSetBytes)} / 缓存 {fmtKB(dashboard.ram.cacheUsedBytes)}
            </div>
          )}
          <div style={{ marginTop: 6, color: '#6ee7b7' }}>{notice}</div>
        </div>
      </aside>

      <main className="main-pane">
        {tab === 'connect' && (
          <>
            <div className="card row" style={{ justifyContent: 'space-between' }}>
              <div>
                <h3>微信 4.x 本地连接（DPAPI 自动密钥保险箱）</h3>
                <p className="muted" style={{ marginTop: 4 }}>
                  自动扫描 xwechat_files 并解密 global_config 识别账号；数据库密钥通过 wx_key.dll 自动捕获并由系统 DPAPI 加密持久化。
                </p>
              </div>
              <button className="btn btn-primary" disabled={!!busy} onClick={handleDemo}>
                一键载入演练数据体验全流程
              </button>
            </div>

            <div className="card">
              <div className="row" style={{ marginBottom: 12 }}>
                <input
                  className="input"
                  style={{ flex: 1 }}
                  placeholder="可选：手动指定 xwechat_files 路径（留空则全盘自动发现）"
                  value={customRoot}
                  onChange={(e) => setCustomRoot(e.target.value)}
                />
                <button
                  className="btn"
                  onClick={() => api.scanAccounts(customRoot).then((r) => setAccounts(r.accounts))}
                >
                  重新扫描
                </button>
              </div>

              {accounts.length === 0 ? (
                <p className="muted">本机暂未扫描到已登录的微信 4.x `xwechat_files` 目录，可点击右上角「一键载入演练数据」直接测试全部能力。</p>
              ) : (
                accounts.map((acc) => (
                  <div key={acc.id} className="card row" style={{ justifyContent: 'space-between', marginTop: 8 }}>
                    <div>
                      <strong>{acc.nickname || acc.wxid || acc.directoryName}</strong>{' '}
                      <span className={`badge ${acc.hasSavedDbKey ? '' : 'badge-warn'}`}>
                        {acc.hasSavedDbKey ? 'DPAPI 密钥已就绪' : '待自动提取密钥'}
                      </span>
                      <div className="muted">{acc.accountRoot}</div>
                    </div>
                    <button
                      className="btn btn-primary"
                      disabled={!!busy}
                      onClick={() => handleExtractAndConnect(acc)}
                    >
                      {acc.hasSavedDbKey ? '直接连接数据库' : '自动取 Key 并连接'}
                    </button>
                  </div>
                ))
              )}
            </div>
          </>
        )}

        {tab === 'archive' && (
          <div className="chat-layout">
            <div className="card scroll-list">
              <input
                className="input"
                placeholder="筛选会话 / 备注 / wxid..."
                value={sessionFilter}
                onChange={(e) => setSessionFilter(e.target.value)}
              />
              <button className="btn" onClick={() => api.indexForMemory(50).then(() => refreshStatusAll())}>
                批量同步会话至 FTS5 记忆索引
              </button>
              {visibleSessions.map((s) => (
                <div
                  key={s.username}
                  className={`session-item ${activeSession?.username === s.username ? 'active' : ''}`}
                  onClick={() => pickSession(s)}
                >
                  <div style={{ fontWeight: 600, fontSize: 13.5 }}>{s.displayName}</div>
                  <div className="muted" style={{ whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis' }}>
                    {s.lastPreview || s.username}
                  </div>
                </div>
              ))}
            </div>

            <div className="card" style={{ display: 'flex', flexDirection: 'column', gap: 10, overflow: 'hidden' }}>
              <div className="row">
                <input
                  className="input"
                  style={{ flex: 1 }}
                  placeholder="跨会话 FTS5 全文搜索关键词（如：海鲜、评审、Magpie）..."
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                />
                <button
                  className="btn btn-primary"
                  onClick={() => api.searchArchive(searchQuery).then(setSearchHits)}
                >
                  全文检索
                </button>
                {searchHits && (
                  <button className="btn" onClick={() => setSearchHits(null)}>
                    返回当前会话
                  </button>
                )}
              </div>

              <div className="scroll-list">
                {searchHits ? (
                  searchHits.map((h) => (
                    <div key={h.chunkId} className="pre-box">
                      <strong>《{h.sessionName}》</strong> <span className="muted">({fmtTime(h.endTime)})</span>
                      <div style={{ marginTop: 6 }}>{h.transcript}</div>
                    </div>
                  ))
                ) : (
                  messages.map((m) => (
                    <div key={`${m.localId}-${m.createTime}`} className={`msg-bubble ${m.isSelf ? 'self' : ''}`}>
                      <div className="muted" style={{ marginBottom: 3 }}>
                        #{m.localId} {m.senderName} · {fmtTime(m.createTime)}
                      </div>
                      <div>{m.rawContent}</div>
                    </div>
                  ))
                )}
              </div>
            </div>
          </div>
        )}

        {tab === 'ask' && (
          <>
            <div className="card row" style={{ justifyContent: 'space-between' }}>
              <div>
                <h3>问问微信 · 直连本机 Magpie 网关（零 API Key）</h3>
                <p className="muted" style={{ marginTop: 4 }}>
                  网关地址：{magpie?.gatewayUrl || 'http://127.0.0.1:3425'} · 状态：
                  {magpie?.running ? '在线' : '待机（提问时自动无窗口拉起 magpie serve）'}
                </p>
              </div>
              <div className="row">
                <select
                  className="select"
                  value={selectedModel}
                  onChange={(e) => setSelectedModel(e.target.value)}
                >
                  {(magpie?.models || []).map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.id} ({m.displayName})
                    </option>
                  ))}
                </select>
                <button className="btn" onClick={() => api.wakeMagpie().then(setMagpie)}>
                  唤醒网关
                </button>
              </div>
            </div>

            <div className="card">
              <div className="row">
                <input
                  className="input"
                  style={{ flex: 1 }}
                  placeholder="用自然语言提问，例如：周六给老爸过生日有什么饮食禁忌？或者 v1.0 评审在哪个房间？"
                  value={question}
                  onChange={(e) => setQuestion(e.target.value)}
                  onKeyDown={(e) => e.key === 'Enter' && handleAsk()}
                />
                <label className="muted row" style={{ gap: 5 }}>
                  <input
                    type="checkbox"
                    checked={autoExtract}
                    onChange={(e) => setAutoExtract(e.target.checked)}
                  />
                  自动沉淀长期记忆
                </label>
                <button className="btn btn-primary" disabled={busy === 'ask'} onClick={handleAsk}>
                  {busy === 'ask' ? 'Magpie 思考中...' : '发送提问'}
                </button>
              </div>

              {aiResult && (
                <div style={{ marginTop: 14, display: 'flex', flexDirection: 'column', gap: 12 }}>
                  <div className="pre-box">
                    <div className="muted" style={{ marginBottom: 6 }}>
                      模型：{aiResult.modelUsed}{' '}
                      {aiResult.autoStartedGateway ? '（已自动唤醒本机 Magpie 服务）' : ''}
                    </div>
                    {aiResult.answer}
                  </div>
                  <div className="grid-2">
                    <div className="pre-box">
                      <strong>命中的原话证据 ({aiResult.evidences.length})</strong>
                      {aiResult.evidences.map((ev) => (
                        <div key={ev.chunkId} style={{ marginTop: 8 }}>
                          <div className="muted">《{ev.sessionName}》 #{ev.firstLocalId}~#{ev.lastLocalId}</div>
                          <div>{ev.transcript}</div>
                        </div>
                      ))}
                    </div>
                    <div className="pre-box">
                      <strong>召回的长期语义记忆 ({aiResult.recalledFacts.length})</strong>
                      {aiResult.recalledFacts.map((f) => (
                        <div key={f.id} style={{ marginTop: 8 }}>
                          <span className="badge">{f.kind}</span> <strong>{f.subject}</strong>：{f.fact}
                        </div>
                      ))}
                    </div>
                  </div>
                </div>
              )}
            </div>
          </>
        )}

        {tab === 'memory' && dashboard && (
          <>
            <div className="grid-2">
              <div className="card">
                <h3>Layer A · 系统运行内存 (System RAM)</h3>
                <div className="grid-2" style={{ marginTop: 12 }}>
                  <div>
                    <div className="muted">进程物理内存 (Working Set)</div>
                    <div className="metric-val">{fmtMB(dashboard.ram.processWorkingSetBytes)}</div>
                  </div>
                  <div>
                    <div className="muted">TinyLFU 页面缓存占用 / 预算</div>
                    <div className="metric-val">
                      {fmtKB(dashboard.ram.cacheUsedBytes)} / {fmtMB(dashboard.ram.cacheBudgetBytes)}
                    </div>
                  </div>
                  <div>
                    <div className="muted">SymbolInterner 符号去重节省</div>
                    <div className="metric-val">{fmtKB(dashboard.ram.interner.estimatedSavedBytes)}</div>
                  </div>
                  <div>
                    <div className="muted">缓存命中率 ({dashboard.ram.cachedPageCount} 页)</div>
                    <div className="metric-val">{dashboard.ram.hitRatePercent.toFixed(1)}%</div>
                  </div>
                </div>
                <div className="row" style={{ marginTop: 14 }}>
                  <span className="muted">预算上限 (MB):</span>
                  <input
                    type="number"
                    className="input"
                    style={{ width: 90 }}
                    value={budgetMb}
                    onChange={(e) => setBudgetMb(Number(e.target.value))}
                  />
                  <button
                    className="btn"
                    onClick={() => api.updateRamBudget(budgetMb).then(() => refreshStatusAll())}
                  >
                    应用预算
                  </button>
                  <button className="btn" onClick={() => api.trimRamCache().then(() => refreshStatusAll())}>
                    一键释放冷缓存
                  </button>
                </div>
              </div>

              <div className="card">
                <h3>Layer B · AI 三层认知记忆库 (SQLite WAL)</h3>
                <div className="grid-2" style={{ marginTop: 12 }}>
                  <div>
                    <div className="muted">Tier 1 工作记忆轮次 / 字符</div>
                    <div className="metric-val">
                      {dashboard.cognitive.workingTurns} 轮 ({dashboard.cognitive.workingChars} 字)
                    </div>
                  </div>
                  <div>
                    <div className="muted">Tier 2 情景分块 / 已索引消息</div>
                    <div className="metric-val">
                      {dashboard.cognitive.episodicChunks} 块 / {dashboard.cognitive.indexedMessages} 条
                    </div>
                  </div>
                  <div>
                    <div className="muted">Tier 3 长期语义事实卡片</div>
                    <div className="metric-val">{dashboard.cognitive.semanticFacts} 条</div>
                  </div>
                  <div>
                    <div className="muted">置顶核心记忆</div>
                    <div className="metric-val">{dashboard.cognitive.pinnedFacts} 条</div>
                  </div>
                </div>
                <div className="row" style={{ marginTop: 14 }}>
                  <button className="btn" onClick={() => api.clearWorkingMemory().then(() => refreshStatusAll())}>
                    清空当前工作记忆窗口
                  </button>
                </div>
              </div>
            </div>

            <div className="card">
              <h3>长期语义记忆卡片（支持艾宾浩斯时间衰减、访问强化与原话溯源）</h3>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginTop: 12 }}>
                {dashboard.facts.map((f) => (
                  <div key={f.id} className="pre-box row" style={{ justifyContent: 'space-between' }}>
                    <div style={{ flex: 1 }}>
                      <span className="badge">{f.kind}</span> <strong>{f.subject}</strong>：{f.fact}
                      <div className="muted" style={{ marginTop: 4 }}>
                        来源：《{f.sourceSessionName}》 #{f.sourceLocalId} · 有效权重 {f.effectiveScore.toFixed(2)} · 命中 {f.accessCount} 次
                      </div>
                    </div>
                    <div className="row">
                      <button
                        className="btn"
                        onClick={() => api.togglePinFact(f.id).then(() => refreshStatusAll())}
                      >
                        {f.pinned ? '取消置顶' : '置顶'}
                      </button>
                      <button
                        className="btn"
                        onClick={() => api.deleteFact(f.id).then(() => refreshStatusAll())}
                      >
                        遗忘
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </>
        )}
      </main>
    </div>
  )
}
