use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::RwLock;
use tokio::runtime::Runtime;
use tracememo_core::discovery::{discover_accounts_in_root, discover_xwechat_roots};
use tracememo_core::key_store::{extract_db_key_interactive, DpapiKeyVault};
use tracememo_core::wcdb_ffi::WcdbConnection;
use tracememo_core::{
    compute_group_analytics, ArchiveWarehouse, ArchiveWarehouseStats, ChatMessage,
    GroupAnalyticsSummary, GroupMemberProfile, MessageFilterRules, MonitorConfig, SessionSummary,
    WechatAccountCandidate,
};
use tracememo_magpie::{AskWechatResponse, MagpieGatewayClient, MagpieStatus};
use tracememo_memory::{CognitiveMemoryStore, RamGovernor};

pub enum SourceMode {
    Disconnected,
    Live(Arc<WcdbConnection>),
}

pub struct DecodedMediaThumb {
    pub color_image: eframe::egui::ColorImage,
    pub display_size: [f32; 2],
    pub full_file_path: PathBuf,
    pub is_sticker: bool,
}

pub enum BgEvent {
    AccountsScanned(Vec<WechatAccountCandidate>),
    Connected {
        title: String,
        sessions: Vec<SessionSummary>,
    },
    SessionDataLoaded {
        req_id: u64,
        session_id: String,
        messages: Vec<ChatMessage>,
        members: Vec<GroupMemberProfile>,
        analytics: GroupAnalyticsSummary,
    },
    ConnectFailed(String),
    MagpieUpdated(MagpieStatus),
    AskFinished(Result<AskWechatResponse, String>),
    PosterSummaryReady(Result<String, String>),
    StudioRefreshed {
        dossier: crate::group_intel::GroupIntelDossier,
        rendered: Option<crate::poster::RenderedPoster>,
    },
    MediaReady {
        key: String,
        media: Option<DecodedMediaThumb>,
    },
    OcrFinished {
        key: String,
        result: Result<String, String>,
    },
    AnnualProgress(String),
    AnnualReportReady(Result<crate::annual_report::AnnualReport, String>),
    AnnualAiReady(Result<String, String>),
    SelfAnalysisReady(Result<String, String>),
    FullHistoryProgress(String),
    FullHistoryVaultUpdated(crate::full_history::FullPmVault),
    FullHistoryIndexDone(Result<String, String>),
    FullHistorySynthDone {
        self_only: bool,
        result: Result<String, String>,
    },
    HistoryProgress(String),
    HistoryFinished(Result<String, String>),
    WarehouseSynced(Result<ArchiveWarehouseStats, String>),
    Toast(String),
}

pub struct SharedCore {
    pub resource_root: PathBuf,
    pub app_data_dir: PathBuf,
    pub vault: DpapiKeyVault,
    pub warehouse: ArchiveWarehouse,
    pub ram: RamGovernor,
    pub memory: CognitiveMemoryStore,
    pub magpie: MagpieGatewayClient,
    pub mode: RwLock<SourceMode>,
    pub ingested_watermarks: RwLock<std::collections::HashMap<String, i64>>,
}

pub struct BackendBridge {
    pub core: Arc<SharedCore>,
    pub rt: Runtime,
    pub tx: Sender<BgEvent>,
    pub rx: Receiver<BgEvent>,
}

impl BackendBridge {
    pub fn initialize() -> anyhow::Result<Self> {
        let app_data_dir = dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("TraceMemo-RS");
        std::fs::create_dir_all(&app_data_dir)?;
        let resource_root = locate_resources();

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;

        let vault = DpapiKeyVault::new(&app_data_dir)?;
        let warehouse = ArchiveWarehouse::open(&app_data_dir)?;
        // 默认 32 MB 内存预算，老旧 4GB/8GB 核显笔记本也能丝滑运行
        let ram = RamGovernor::new(32);
        let primary_redb = app_data_dir.join("cognitive_memory.redb");
        let memory = match CognitiveMemoryStore::open(&primary_redb) {
            Ok(m) => {
                // 顺手清理历史残留的临时副本
                if let Ok(rd) = std::fs::read_dir(&app_data_dir) {
                    for ent in rd.flatten() {
                        let name = ent.file_name().to_string_lossy().to_string();
                        if name.starts_with("cognitive_memory_") && name.ends_with(".redb") {
                            let _ = std::fs::remove_file(ent.path());
                        }
                    }
                }
                m
            }
            Err(_) => {
                // 若主 redb 被后台残留进程或并发双击锁住，自动复制并降级到独立进程库，杜绝闪退！
                let fallback_redb = app_data_dir.join(format!("cognitive_memory_{}.redb", std::process::id()));
                let _ = std::fs::copy(&primary_redb, &fallback_redb);
                CognitiveMemoryStore::open(&fallback_redb)?
            }
        };
        purge_legacy_demo_entries(&memory);
        let magpie = MagpieGatewayClient::new();

        let core = Arc::new(SharedCore {
            resource_root,
            app_data_dir,
            vault,
            warehouse,
            ram,
            memory,
            magpie,
            mode: RwLock::new(SourceMode::Disconnected),
            ingested_watermarks: RwLock::new(std::collections::HashMap::new()),
        });

        let (tx, rx) = mpsc::channel();
        Ok(Self { core, rt, tx, rx })
    }

    pub fn load_messages(&self, session_id: &str, session_name: &str) -> Vec<ChatMessage> {
        self.load_messages_with_limit(session_id, session_name, 1000, None)
    }

    pub fn load_messages_with_limit(
        &self,
        session_id: &str,
        session_name: &str,
        limit: usize,
        filters: Option<&MessageFilterRules>,
    ) -> Vec<ChatMessage> {
        let key = format!("msg:{session_id}:{limit}");
        let raw_msgs = if let Some(cached) = self.core.ram.get_message_page(&key) {
            cached
        } else {
            let fetched = match &*self.core.mode.read() {
                SourceMode::Disconnected => return Vec::new(),
                SourceMode::Live(conn) => conn.fetch_messages_bounded(session_id, limit).unwrap_or_default(),
            };
            if !fetched.is_empty() {
                let last_id = fetched.last().map(|m| m.local_id).unwrap_or(0);
                self.core.ram.put_message_page(key, &fetched);
                let already = self.core.ingested_watermarks.read().get(session_id).copied().unwrap_or(-1);
                if last_id != already {
                    self.core.ingested_watermarks.write().insert(session_id.to_string(), last_id);
                    let _ = self.core.memory.ingest_session_messages(session_id, session_name, &fetched);
                }
            }
            fetched
        };
        match filters {
            Some(f) => raw_msgs.into_iter().filter(|m| f.should_keep(m)).collect(),
            None => raw_msgs,
        }
    }

    pub fn spawn_load_session(
        &self,
        req_id: u64,
        session_id: String,
        session_name: String,
        limit: usize,
        filters: Option<MessageFilterRules>,
        need_members: bool,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let sid_cl = session_id.clone();
            let (messages, members, analytics) = tokio::task::spawn_blocking(move || {
                let key = format!("msg:{sid_cl}:{limit}");
                let raw_msgs = if let Some(cached) = core.ram.get_message_page(&key) {
                    cached
                } else {
                    let fetched = match &*core.mode.read() {
                        SourceMode::Disconnected => Vec::new(),
                        SourceMode::Live(conn) => conn.fetch_messages_bounded(&sid_cl, limit).unwrap_or_default(),
                    };
                    if !fetched.is_empty() {
                        let last_id = fetched.last().map(|m| m.local_id).unwrap_or(0);
                        core.ram.put_message_page(key, &fetched);
                        let already = core.ingested_watermarks.read().get(&sid_cl).copied().unwrap_or(-1);
                        if last_id != already {
                            core.ingested_watermarks.write().insert(sid_cl.clone(), last_id);
                            let _ = core.memory.ingest_session_messages(&sid_cl, &session_name, &fetched);
                        }
                    }
                    fetched
                };
                let msgs: Vec<ChatMessage> = match filters {
                    Some(ref f) => raw_msgs.into_iter().filter(|m| f.should_keep(m)).collect(),
                    None => raw_msgs,
                };
                let members = if need_members && sid_cl.ends_with("@chatroom") {
                    match &*core.mode.read() {
                        SourceMode::Live(conn) => conn.fetch_group_members(&sid_cl).unwrap_or_default(),
                        SourceMode::Disconnected => Vec::new(),
                    }
                } else {
                    Vec::new()
                };
                let analytics = if !members.is_empty() {
                    compute_group_analytics(&msgs, &members)
                } else {
                    GroupAnalyticsSummary::default()
                };
                (msgs, members, analytics)
            })
            .await
            .unwrap_or_default();

            let _ = tx.send(BgEvent::SessionDataLoaded {
                req_id,
                session_id,
                messages,
                members,
                analytics,
            });
            ctx.request_repaint();
        });
    }

    pub fn load_group_members(&self, chatroom_id: &str) -> Vec<GroupMemberProfile> {
        match &*self.core.mode.read() {
            SourceMode::Disconnected => Vec::new(),
            SourceMode::Live(conn) => conn.fetch_group_members(chatroom_id).unwrap_or_default(),
        }
    }

    pub fn spawn_import_history(&self, session: Option<SessionSummary>, ctx: eframe::egui::Context) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let result = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
                let conn = match &*core.mode.read() {
                    SourceMode::Live(conn) => Arc::clone(conn),
                    SourceMode::Disconnected => anyhow::bail!("请先连接微信数据库"),
                };
                conn.refresh_history_catalog()?;
                let sessions = match session { Some(s) => vec![s], None => conn.fetch_sessions()? };
                let mut total = 0;
                for (index, session) in sessions.iter().enumerate() {
                    let report = |count| {
                        let _ = progress_tx.send(BgEvent::HistoryProgress(format!(
                            "归档 {}/{} · {} · 已读 {} 条", index + 1, sessions.len(), session.display_name, count
                        )));
                        progress_ctx.request_repaint();
                    };
                    report(0);
                    total += core.warehouse.import_studio_history(&conn, &session.username, report)
                        .map_err(|error| anyhow::anyhow!("{}：{error:#}", session.display_name))?;
                }
                Ok(format!("归档完成 · {} 个会话 · {} 条消息", sessions.len(), total))
            }).await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string()));
            let _ = tx.send(BgEvent::HistoryFinished(result));
            ctx.request_repaint();
        });
    }

    pub fn spawn_generate_annual_report(
        &self,
        period: crate::annual_report::ReportPeriod,
        year: i32,
        scope: crate::annual_report::AnnualScope,
        target_session: Option<SessionSummary>,
        all_sessions: Vec<SessionSummary>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let res = tokio::task::spawn_blocking(move || {
                let conn = match &*core.mode.read() {
                    SourceMode::Live(c) => Arc::clone(c),
                    SourceMode::Disconnected => anyhow::bail!("请先连接微信数据库后再生成总结"),
                };
                crate::annual_report::build_annual_report(
                    &conn,
                    period,
                    year,
                    scope,
                    target_session.as_ref(),
                    &all_sessions,
                    |msg| {
                        let _ = progress_tx.send(BgEvent::AnnualProgress(msg));
                        progress_ctx.request_repaint();
                    },
                )
            })
            .await
            .map_err(|e| format!("后台统计异常: {e}"))
            .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = tx.send(BgEvent::AnnualReportReady(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_annual_ai_commentary(
        &self,
        report: crate::annual_report::AnnualReport,
        ai_cfg: crate::annual_report::AiProviderConfig,
        magpie_model: Option<String>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let cap = if ai_cfg.max_samples == 0 { 1000 } else { ai_cfg.max_samples };
            let sys = "你是顶级人物特稿作家与深度心理洞察师，正在为用户撰写一份极其详尽、令人起鸡皮疙瘩的超详细深度报告（2000~2800 字）。\n\
                 写作铁律：\n\
                 1. 严禁空洞鸡汤与公文套话（禁止写『时光飞逝』『收获满满』『值得铭记』等废话）！\n\
                 2. 充分挖掘数据与原话细节，至少引用 6 句真实聊天原话或具体日期作为铁证。\n\
                 3. 语气像一位非常懂你的老友：犀利通透、有细节、有温度、不敷衍。\n\
                 4. 严格按以下 7 个专题章节详尽展开：\n\
                 【一、总判词与灵魂关键词】1 个 4~6 字极具画面感的关键词 + 一针见血的总判词\n\
                 【二、时间轴复盘：起伏脉络与关键节点】结合周期内数据波峰波谷和真实原话，还原你这段时间在忙什么、经历了哪些转折\n\
                 【三、事业 / 搞钱 / 成长主线】从对话细节中提炼你的核心关注、主攻方向、卡点与野心\n\
                 【四、人际磁场与核心关系】逐一点评 Top 联系榜中的关键人物、发收比与互动张力（如有双人档案请重点展开）\n\
                 【五、情绪潮汐、压力源与消费/兴趣偏好】结合深夜作息、热词与日常切片，剖析让你焦虑和让你开心的真实触发点\n\
                 【六、高光金句档案】精选 5 句最具代表性的真实原话，每句附 1 句毒舌或温暖点评\n\
                 【七、写给下一阶段的 3 条狠准建议】具体、克制、有行动感\n\
                 5. 所有事实、人名、数字、原话必须严格来自输入档案，绝不编造。";
            let res = run_map_reduce_analysis(
                &core,
                &tx,
                &ctx,
                &report,
                &ai_cfg,
                magpie_model.as_deref(),
                false,
                cap,
                sys,
            )
            .await;
            let _ = tx.send(BgEvent::AnnualAiReady(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_self_analysis(
        &self,
        report: crate::annual_report::AnnualReport,
        ai_cfg: crate::annual_report::AiProviderConfig,
        magpie_model: Option<String>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let cap = if ai_cfg.max_samples == 0 { 1000 } else { ai_cfg.max_samples };
            let sys = "你是顶级荣格心理分析师、行为语言学家，同时也像一位非常懂用户的挚友。\n\
                 你收到的全部原话与分批笔记都【严格只来自用户本人发出的微信记录】（不含他人发言）。\n\
                 请撰写一份极其详尽、令人有『被彻底看透』感的超详细深度自我剖析长文（2000~2800 字）。\n\
                 写作铁律：\n\
                 1. 严禁星座式万金油套话（禁止写『你表面坚强内心柔软』这类放谁身上都对的废话）！\n\
                 2. 必须充分引用用户的真实口头禅、句长/提问率/感叹率、面对不同人的表达切换，以及至少 6 句用户本人发出的真实原话作为铁证。\n\
                 3. 严格按以下 7 个章节详尽剖析：\n\
                 【一、核心人格底色 & 推测 MBTI / 能量结构】给出 1 个精准人格标签 + 结合行为证据详细推导性格倾向\n\
                 【二、语言指纹与潜意识口头禅拆解】从口头禅、平均句长、提问率、感叹率、表情包习惯，拆解你的表达风格与沟通策略\n\
                 【三、多面人格切换：你在不同人面前的真实面具】结合面对不同对象的话量与句长变化，点破你在谁面前最放松话痨、在谁面前最克制\n\
                 【四、真实欲望、焦虑源与深夜自我对话】结合深夜主动发言与含『我/感觉/觉得/想』的原话，深挖你内心真正执着与不安的事\n\
                 【五、亲密关系与社交边界模式】剖析你的主动性、情绪索取与给予方式、以及潜在的关系期待\n\
                 【六、你最容易忽略的 3 个思维盲区与防御机制】直白犀利但善意，每条必须附原话或数据佐证\n\
                 【七、给自己的 30 天可落地进化处方】给出 3 条具体、克制、能立刻执行的小步改变\n\
                 4. 所有事实、人名、数字、原话必须严格来自输入档案，绝不编造。";
            let res = run_map_reduce_analysis(
                &core,
                &tx,
                &ctx,
                &report,
                &ai_cfg,
                magpie_model.as_deref(),
                true,
                cap,
                sys,
            )
            .await;
            let _ = tx.send(BgEvent::SelfAnalysisReady(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_full_pm_index(
        &self,
        sessions: Vec<SessionSummary>,
        ai_cfg: crate::annual_report::AiProviderConfig,
        magpie_model: Option<String>,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let tx_p = tx.clone();
            let ctx_p = ctx.clone();
            let core_scan = Arc::clone(&core);
            let scan_res = tokio::task::spawn_blocking(move || {
                let conn = match &*core_scan.mode.read() {
                    SourceMode::Live(c) => Arc::clone(c),
                    SourceMode::Disconnected => anyhow::bail!("数据库尚未连接"),
                };
                crate::full_history::collect_all_private_batches(&conn, &sessions, |msg| {
                    let _ = tx_p.send(BgEvent::FullHistoryProgress(msg));
                    ctx_p.request_repaint();
                })
            })
            .await
            .map_err(|e| format!("后台扫描异常: {e}"))
            .and_then(|r| r.map_err(|e| e.to_string()));

            let (sess_cnt, merged_cnt, batches) = match scan_res {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send(BgEvent::FullHistoryIndexDone(Err(e)));
                    ctx.request_repaint();
                    return;
                }
            };

            let mut vault = crate::full_history::FullPmVault::load(&core.app_data_dir);
            vault.last_scanned_sessions = sess_cnt;
            vault.last_scanned_merged_msgs = merged_cnt;
            vault.save(&core.app_data_dir);
            let _ = tx.send(BgEvent::FullHistoryVaultUpdated(vault.clone()));

            let total_b = batches.len();
            if total_b == 0 {
                let _ = tx.send(BgEvent::FullHistoryIndexDone(Ok(
                    "未扫描到有效私聊文字记录".into(),
                )));
                ctx.request_repaint();
                return;
            }

            let map_sys = "你是顶级传记研究员与心理行为分析师。你正在逐月精读用户的【纯私聊】历史记录（不含群聊）。\n\
                           请提炼出 550~750 字的高密度月度记忆档案：\n\
                           1. 【本月主线与关键转折】用户在忙什么、经历哪些大事或情绪转折；\n\
                           2. 【核心私聊关系】提到或高频互动的关键人物与关系状态；\n\
                           3. 【自我状态与性格侧写】从「我→对象」的发言中，提炼用户本人的心态、焦虑、执着、口头禅或盲区；\n\
                           4. 【原话铁证】原样摘录 5~7 句最具代表性的真实原话（保留日期和对象）。\n\
                           严禁编造，拒绝空话套话。";

            let mut newly_done = 0usize;
            let mut skipped = 0usize;
            for (idx, b) in batches.iter().enumerate() {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = tx.send(BgEvent::FullHistoryIndexDone(Ok(format!(
                        "已安全暂停：本轮新精读 {newly_done} 批，累计已缓存 {} / {total_b} 批（下次点击自动续跑）",
                        vault.digests.len()
                    ))));
                    ctx.request_repaint();
                    return;
                }
                if let Some(old) = vault.digests.get(&b.key) {
                    if old.msg_count == b.msg_count && !old.digest.trim().is_empty() {
                        skipped += 1;
                        continue;
                    }
                }
                let _ = tx.send(BgEvent::FullHistoryProgress(format!(
                    "全量私聊建库：正在精读 {}（第 {}/{total_b} 批 · {} 条合并私聊 · 已缓存 {} 批）…",
                    b.month_label,
                    idx + 1,
                    b.msg_count,
                    vault.digests.len()
                )));
                ctx.request_repaint();

                let usr = format!(
                    "时间切片：{}（共 {} 条高信号合并私聊，其中我发出 {} 条）\n\n{}",
                    b.month_label, b.msg_count, b.self_count, b.body
                );
                match call_llm_once(&core, &ai_cfg, magpie_model.as_deref(), map_sys, &usr, 0.35).await {
                    Ok(digest) => {
                        vault.digests.insert(
                            b.key.clone(),
                            crate::full_history::MonthBatchDigest {
                                key: b.key.clone(),
                                month_label: b.month_label.clone(),
                                msg_count: b.msg_count,
                                self_count: b.self_count,
                                digest,
                                updated_at: chrono::Local::now().timestamp(),
                            },
                        );
                        vault.save(&core.app_data_dir);
                        newly_done += 1;
                        let _ = tx.send(BgEvent::FullHistoryVaultUpdated(vault.clone()));
                        ctx.request_repaint();
                    }
                    Err(e) => {
                        let _ = tx.send(BgEvent::FullHistoryIndexDone(Err(format!(
                            "在 {} 中断（已保存前面 {} 批，可直接点续跑）：{e}",
                            b.month_label,
                            vault.digests.len()
                        ))));
                        ctx.request_repaint();
                        return;
                    }
                }
            }

            let _ = tx.send(BgEvent::FullHistoryIndexDone(Ok(format!(
                "全量私聊建库完成！本轮新精读 {newly_done} 批、命中缓存 {skipped} 批，共沉淀 {} 个月度档案（覆盖 {} 条合并私聊）",
                vault.digests.len(),
                vault.total_cached_msgs()
            ))));
            ctx.request_repaint();
        });
    }

    pub fn spawn_full_pm_synthesize(
        &self,
        ai_cfg: crate::annual_report::AiProviderConfig,
        magpie_model: Option<String>,
        self_only: bool,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let mut vault = crate::full_history::FullPmVault::load(&core.app_data_dir);
            if vault.digests.is_empty() {
                let _ = tx.send(BgEvent::FullHistorySynthDone {
                    self_only,
                    result: Err("请先点击「开始/继续全量建库」，至少完成 1 个月度切片精读".into()),
                });
                ctx.request_repaint();
                return;
            }

            // 按时间顺序拼接全部月度记忆档案；若总字数 > 58,000 字，自动按年份做二级浓缩，绝不爆上下文
            let mut raw_blocks: Vec<String> = Vec::new();
            let mut total_chars = 0usize;
            for d in vault.digests.values() {
                let blk = format!(
                    "=== {}（{}条有效私聊，我发{}条）===\n{}\n",
                    d.month_label, d.msg_count, d.self_count, d.digest
                );
                total_chars += blk.chars().count();
                raw_blocks.push(blk);
            }

            let corpus = if total_chars <= 58_000 {
                raw_blocks.join("\n")
            } else {
                let mut by_year: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
                for (k, d) in &vault.digests {
                    let y = k.chars().take(4).collect::<String>();
                    by_year.entry(y).or_default().push_str(&format!(
                        "[{}] {}\n",
                        d.month_label, d.digest
                    ));
                }
                let mut year_digests = Vec::new();
                let yn = by_year.len();
                for (i, (y, text)) in by_year.into_iter().enumerate() {
                    let _ = tx.send(BgEvent::FullHistoryProgress(format!(
                        "历史跨度较大，正在做二级年度浓缩：{y} 年 ({}/{yn})…",
                        i + 1
                    )));
                    ctx.request_repaint();
                    let y_sys = "请将这一整年的月度私聊精读档案无损浓缩为 1,000 字年度核心纪要，保留所有关键转折、重要人物、自我性格演化与 5 句最经典原话。";
                    match call_llm_once(&core, &ai_cfg, magpie_model.as_deref(), y_sys, &text, 0.35).await {
                        Ok(ynote) => year_digests.push(format!("=== {y} 年度核心纪要 ===\n{ynote}")),
                        Err(e) => {
                            let _ = tx.send(BgEvent::FullHistorySynthDone {
                                self_only,
                                result: Err(e),
                            });
                            ctx.request_repaint();
                            return;
                        }
                    }
                }
                year_digests.join("\n\n")
            };

            let _ = tx.send(BgEvent::FullHistoryProgress(if self_only {
                "正在基于 100% 全量私聊档案撰写终极自我剖析（约 30~60 秒）…".into()
            } else {
                "正在基于 100% 全量私聊档案撰写全量人生编年史总评（约 30~60 秒）…".into()
            }));
            ctx.request_repaint();

            let sys = if self_only {
                "你是顶级荣格心理分析师与人物传记作者。你面前是用户【100% 全量微信私聊历史】沉淀出的完整月度/年度记忆档案。\n\
                 请撰写一份 2500~3500 字、令人震撼且彻底看透自己的《全量历史终极自我剖析》：\n\
                 【一、贯穿全周期的核心人格底色 & MBTI/能量结构】\n\
                 【二、跨时间线的自我演化轨迹】从最早记录到最近，你的心态、关注点与成熟度发生了哪些真实变化\n\
                 【三、你在亲密关系与社交中的真实模式】爱与被爱的方式、边界感、主动与克制\n\
                 【四、反复出现的 3 个深层情绪触发点与执念】\n\
                 【五、最难自察的 3 个长期思维盲区与防御机制】（必须附跨月份原话铁证）\n\
                 【六、写给未来自己的终极进化指南】3 条一针见血的长期建议\n\
                 严禁星座式空话与鸡汤，所有论断必须有具体时间与真实原话支撑。"
            } else {
                "你是顶级非虚构人物传记作家。你面前是用户【100% 全量微信私聊历史】沉淀出的完整月度/年度记忆档案。\n\
                 请撰写一份 2500~3500 字的《微信私聊全量历史编年史总评》：\n\
                 【一、人生总判词与灵魂主线】\n\
                 【二、完整时间线编年史】按阶段还原这段历史里的起承转合与关键人生节点\n\
                 【三、事业、搞钱与个人成长脉络】\n\
                 【四、生命中留下的核心人物图谱】点名分析最重要的私聊对象与关系演变\n\
                 【五、全量高光原话博物馆】精选 6~8 句跨越不同时期的真实原话并点评\n\
                 【六、给下一阶段人生的 3 条肺腑之言】\n\
                 所有事实、人名、日期与原话必须严格来自输入档案，绝不编造。"
            };

            let res = call_llm_once(&core, &ai_cfg, magpie_model.as_deref(), sys, &corpus, 0.55).await;
            if let Ok(ref txt) = res {
                if self_only {
                    vault.final_self_portrait = txt.clone();
                } else {
                    vault.final_life_report = txt.clone();
                }
                vault.save(&core.app_data_dir);
                let _ = tx.send(BgEvent::FullHistoryVaultUpdated(vault));
            }
            let _ = tx.send(BgEvent::FullHistorySynthDone { self_only, result: res });
            ctx.request_repaint();
        });
    }

    pub fn spawn_sync_warehouse(
        &self,
        cfg: MonitorConfig,
        sessions: Vec<SessionSummary>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || {
                let conn = match &*core.mode.read() {
                    SourceMode::Live(c) => Arc::clone(c),
                    SourceMode::Disconnected => anyhow::bail!("数据库尚未连接"),
                };
                let (st, batches) = core.warehouse.sync_watched(&conn, &cfg, &sessions)?;
                for (sid, sname, msgs) in batches {
                    let _ = core.memory.ingest_session_messages(&sid, &sname, &msgs);
                }
                Ok(st)
            })
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("后台同步异常: {e}")))
            .map_err(|e| e.to_string());

            let _ = tx.send(BgEvent::WarehouseSynced(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_offline_ocr(
        &self,
        key: String,
        session_id: String,
        session_name: String,
        local_id: i64,
        create_time: i64,
        sender_name: String,
        img_path: PathBuf,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || crate::services_ext::run_windows_offline_ocr(&img_path))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("OCR 线程异常: {e}")))
                .map_err(|e| e.to_string());

            if let Ok(ref text) = res {
                if !text.trim().is_empty() {
                    // 将识别出的图片文字写入本地情景记忆索引，使跨群搜索和 AI 问答可直接搜到图中文字
                    let synthetic = ChatMessage {
                        local_id,
                        server_id: None,
                        session_id: session_id.clone(),
                        create_time,
                        is_self: false,
                        message_type: 1,
                        sender_id: sender_name.clone(),
                        sender_name,
                        raw_content: format!("[图片OCR文字] {text}"),
                        parsed: tracememo_core::ParsedMessageBody::Text {
                            text: format!("[图片文字] {}", text.replace('\n', " ")),
                        },
                    };
                    let _ = core.memory.ingest_session_messages(
                        &format!("{session_id}#ocr_{local_id}"),
                        &format!("{session_name} (图片识字)"),
                        &[synthetic],
                    );
                }
            }
            let _ = tx.send(BgEvent::OcrFinished { key, result: res });
            ctx.request_repaint();
        });
    }

    pub fn export_session_file(
        &self,
        fmt: &str,
        session_name: &str,
        messages: &[ChatMessage],
    ) -> anyhow::Result<PathBuf> {
        let out_dir = dirs::desktop_dir().unwrap_or_else(|| self.core.app_data_dir.clone());
        let safe: String = session_name
            .chars()
            .filter(|c| !r#"\/:*?"<>|"#.contains(*c))
            .take(24)
            .collect();
        let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
        let path = out_dir.join(format!("聊天记录_{safe}_{stamp}.{fmt}"));
        let guard = self.core.mode.read();
        let conn = match &*guard {
            SourceMode::Live(c) => Some(c.as_ref()),
            SourceMode::Disconnected => None,
        };
        match fmt {
            "html" => tracememo_core::export_messages_html(&path, session_name, messages)?,
            "jsonl" => tracememo_core::export_messages_jsonl(&path, session_name, messages, conn)?,
            _ => tracememo_core::export_messages_csv(&path, session_name, messages, conn)?,
        }
        Ok(path)
    }

    pub fn spawn_rescan(&self, custom_root: Option<String>, ctx: eframe::egui::Context) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let roots = match custom_root.filter(|s| !s.trim().is_empty()) {
                Some(s) => vec![PathBuf::from(s.trim())],
                None => discover_xwechat_roots(),
            };
            let mut accounts = Vec::new();
            for r in &roots {
                accounts.extend(discover_accounts_in_root(r, &core.vault));
            }
            let _ = tx.send(BgEvent::AccountsScanned(accounts));
            ctx.request_repaint();
        });
    }

    pub fn spawn_startup_probe(&self, ctx: eframe::egui::Context) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tokio::task::spawn_blocking(crate::poster::shared_svg_fontdb);
            let mp = core.magpie.inspect_status().await;
            let _ = tx.send(BgEvent::MagpieUpdated(mp));

            let roots = discover_xwechat_roots();
            let mut accounts = Vec::new();
            for r in &roots {
                accounts.extend(discover_accounts_in_root(r, &core.vault));
            }
            let all_keys = core.vault.all_saved_keys();
            for acc in &mut accounts {
                if !acc.has_session_db {
                    continue;
                }
                let root_path = PathBuf::from(&acc.account_root);
                let mut candidate_keys = Vec::new();
                if let Ok(Some(k)) = core.vault.load_key(&root_path) {
                    candidate_keys.push(k);
                }
                for k in &all_keys {
                    if !candidate_keys.contains(k) {
                        candidate_keys.push(k.clone());
                    }
                }
                for key in candidate_keys {
                    if let Ok(conn) = WcdbConnection::open(&core.resource_root, &root_path, &key) {
                        let _ = core.vault.save_key(&root_path, &key);
                        acc.has_saved_db_key = true;
                        if let Ok(sessions) = conn.fetch_sessions() {
                            let title = acc
                                .nickname
                                .clone()
                                .or_else(|| acc.wxid.clone())
                                .unwrap_or_else(|| acc.directory_name.clone());
                            core.ram.trim_all();
                            core.ram.cache_sessions(sessions.clone());
                            *core.mode.write() = SourceMode::Live(Arc::new(conn));
                            let _ = tx.send(BgEvent::Connected { title, sessions });
                            let _ = tx.send(BgEvent::AccountsScanned(accounts));
                            ctx.request_repaint();
                            return;
                        }
                    }
                }
            }
            let _ = tx.send(BgEvent::AccountsScanned(accounts));
            ctx.request_repaint();
        });
    }

    pub fn spawn_connect_account(
        &self,
        acc: WechatAccountCandidate,
        restart_wechat: bool,
        manual_key: Option<String>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let root = PathBuf::from(&acc.account_root);
            if let Some(mk) = manual_key.filter(|s| !s.trim().is_empty()) {
                if let Err(e) = core.vault.save_key(&root, &mk) {
                    let _ = tx.send(BgEvent::ConnectFailed(format!("手动密钥校验失败: {e}")));
                    ctx.request_repaint();
                    return;
                }
            } else if !core.vault.has_key(&root) || restart_wechat {
                let tx_prog = tx.clone();
                let ctx_prog = ctx.clone();
                let res = tokio::task::spawn_blocking({
                    let core = Arc::clone(&core);
                    let root = root.clone();
                    move || {
                        extract_db_key_interactive(
                            &core.resource_root,
                            &root,
                            &core.vault,
                            Duration::from_secs(60),
                            restart_wechat,
                            move |msg| {
                                let _ = tx_prog.send(BgEvent::Toast(msg));
                                ctx_prog.request_repaint();
                            },
                        )
                    }
                })
                .await;

                match res {
                    Ok(Ok(out)) if out.success => {}
                    Ok(Ok(out)) => {
                        let _ = tx.send(BgEvent::ConnectFailed(out.message));
                        ctx.request_repaint();
                        return;
                    }
                    Ok(Err(e)) => {
                        let _ = tx.send(BgEvent::ConnectFailed(format!("提取密钥出错: {e}")));
                        ctx.request_repaint();
                        return;
                    }
                    Err(e) => {
                        let _ = tx.send(BgEvent::ConnectFailed(format!("后台任务异常: {e}")));
                        ctx.request_repaint();
                        return;
                    }
                }
            }

            match core.vault.load_key(&root).and_then(|k| {
                let key = k.ok_or_else(|| anyhow::anyhow!("尚未保存数据库密钥"))?;
                let conn = WcdbConnection::open(&core.resource_root, &root, &key)?;
                let sessions = conn.fetch_sessions()?;
                Ok((conn, sessions))
            }) {
                Ok((conn, sessions)) => {
                    let title = acc.nickname.or(acc.wxid).unwrap_or(acc.directory_name);
                    core.ram.trim_all();
                    core.ram.cache_sessions(sessions.clone());
                    *core.mode.write() = SourceMode::Live(Arc::new(conn));
                    let _ = tx.send(BgEvent::Connected { title, sessions });
                }
                Err(e) => {
                    let _ = tx.send(BgEvent::ConnectFailed(format!("打开数据库失败: {e}")));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn spawn_ask(
        &self,
        q: String,
        ai_cfg: crate::annual_report::AiProviderConfig,
        model: Option<String>,
        extract: bool,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let use_direct_api = ai_cfg.provider != crate::annual_report::AiProviderKind::LocalMagpie
                && !ai_cfg.api_key.trim().is_empty();
            let res = if use_direct_api {
                let hits = core.memory.search_episodic_evidence(&q, 8).unwrap_or_default();
                let facts = core.memory.recall_relevant_facts(&q, 12).unwrap_or_default();
                let mut ctx_txt = String::new();
                for h in &hits {
                    ctx_txt.push_str(&format!("[会话: {}]\n{}\n\n", h.session_name, h.transcript));
                }
                if !facts.is_empty() {
                    ctx_txt.push_str("【已沉淀长期记忆】：\n");
                    for f in facts.iter().take(12) {
                        ctx_txt.push_str(&format!("- {}: {}\n", f.subject, f.fact));
                    }
                }
                let sys = "你是『迹忆 TraceMemo』私人微信知识库助手。请严格根据提供的真实微信对话切片回答用户问题，给出清晰结论并引用具体会话/原话，严禁编造。";
                let usr = format!("用户问题：{q}\n\n检索到的相关微信记录：\n{ctx_txt}");
                crate::annual_report::call_openai_compatible_chat(&ai_cfg, sys, &usr)
                    .await
                    .map(|answer| AskWechatResponse {
                        answer,
                        model_used: ai_cfg.model.clone(),
                        auto_started_gateway: false,
                        evidences: hits,
                        recalled_facts: facts,
                        newly_extracted_facts: Vec::new(),
                    })
                    .map_err(|e| e.to_string())
            } else {
                let r = core
                    .magpie
                    .ask_with_memory(&core.memory, &q, model.as_deref(), extract)
                    .await
                    .map_err(|e| e.to_string());
                if r.is_ok() {
                    let _ = tx.send(BgEvent::MagpieUpdated(core.magpie.inspect_status().await));
                }
                r
            };
            let _ = tx.send(BgEvent::AskFinished(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_refresh_studio(
        &self,
        sess: SessionSummary,
        cfg: crate::poster::PosterSummaryConfig,
        summary_draft: String,
        need_poster_render: bool,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let out = tokio::task::spawn_blocking(move || {
                let (scoped_msgs, dossier) = load_scoped_dossier_blocking(&core, &sess, &cfg);
                let rendered = if need_poster_render {
                    crate::poster::render_poster_on_demand(
                        &sess.display_name,
                        &scoped_msgs,
                        &dossier,
                        &summary_draft,
                        &cfg,
                    )
                    .ok()
                } else {
                    None
                };
                (dossier, rendered)
            })
            .await;
            if let Ok((dossier, rendered)) = out {
                let _ = tx.send(BgEvent::StudioRefreshed { dossier, rendered });
                ctx.request_repaint();
            }
        });
    }

    pub fn spawn_ai_poster_summary(
        &self,
        sess: SessionSummary,
        cfg: crate::poster::PosterSummaryConfig,
        ai_cfg: crate::annual_report::AiProviderConfig,
        model: Option<String>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let core_cl = Arc::clone(&core);
            let sess_cl = sess.clone();
            let cfg_cl = cfg.clone();
            let prep = tokio::task::spawn_blocking(move || {
                let (scoped_msgs, dossier) = load_scoped_dossier_blocking(&core_cl, &sess_cl, &cfg_cl);
                let transcript = crate::group_intel::build_compressed_transcript(&scoped_msgs, 46_000);
                let prompt = cfg_cl.build_ai_prompt(&sess_cl.display_name, &dossier, &transcript);
                let sys = cfg_cl.system_persona().to_string();
                (dossier, sys, prompt)
            })
            .await;
            let Ok((dossier, sys, prompt)) = prep else { return };
            let _ = tx.send(BgEvent::StudioRefreshed { dossier, rendered: None });
            let use_direct_api = ai_cfg.provider != crate::annual_report::AiProviderKind::LocalMagpie
                && !ai_cfg.api_key.trim().is_empty();
            let res = if use_direct_api {
                crate::annual_report::call_openai_compatible_chat(&ai_cfg, &sys, &prompt)
                    .await
                    .map_err(|e| e.to_string())
            } else {
                core.magpie
                    .complete_direct(&sys, &prompt, model.as_deref(), 0.35)
                    .await
                    .map(|(ans, _)| ans)
                    .map_err(|e| e.to_string())
            };
            let _ = tx.send(BgEvent::PosterSummaryReady(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_load_media(&self, key: String, msg: ChatMessage, ctx: eframe::egui::Context) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let is_sticker = matches!(msg.parsed, tracememo_core::ParsedMessageBody::Sticker { .. });
            let conn_opt = match &*core.mode.read() {
                SourceMode::Live(c) => Some(Arc::clone(c)),
                SourceMode::Disconnected => None,
            };
            let Some(conn) = conn_opt else {
                let _ = tx.send(BgEvent::MediaReady { key, media: None });
                return;
            };

            let cache_dir = core.app_data_dir.join("media-preview");
            let _ = std::fs::create_dir_all(&cache_dir);
            let safe_stem: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();

            // 1) 优先从本地解密原图、缩略图或定位群聊原片视频（后台阻塞线程池）
            let conn_cl = Arc::clone(&conn);
            let msg_cl = msg.clone();
            let (mut thumb_bytes, full_bytes, video_mp4_path, sticker_url) = tokio::task::spawn_blocking(move || {
                if matches!(msg_cl.parsed, tracememo_core::ParsedMessageBody::Video { .. }) {
                    let (mp4, th) = conn_cl.resolve_message_video_files(&msg_cl);
                    let tb = th.and_then(|p| std::fs::read(p).ok());
                    return (tb, None, mp4, None);
                }
                let thumb = conn_cl.load_message_media_bytes(&msg_cl, true);
                let full = if !is_sticker {
                    conn_cl.load_message_media_bytes(&msg_cl, false)
                } else {
                    None
                };
                let url = match &msg_cl.parsed {
                    tracememo_core::ParsedMessageBody::Sticker { md5, url } => url
                        .clone()
                        .filter(|u| u.starts_with("http"))
                        .or_else(|| md5.as_deref().and_then(|m| conn_cl.lookup_emoticon_url(m))),
                    _ => None,
                };
                (thumb, full, None, url)
            })
            .await
            .unwrap_or((None, None, None, None));

            // 2) 若本地无缓存且为公开 CDN 表情包，按需拉取静态预览
            if thumb_bytes.is_none() {
                if let Some(url) = sticker_url {
                    if let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(8)).build() {
                        if let Ok(resp) = client
                            .get(&url)
                            .header("User-Agent", "Mozilla/5.0 MicroMessenger")
                            .header("Referer", "https://weixin.qq.com/")
                            .send()
                            .await
                        {
                            if resp.status().is_success() {
                                if let Ok(b) = resp.bytes().await {
                                    thumb_bytes = Some(b.to_vec());
                                }
                            }
                        }
                    }
                }
            }

            let media = thumb_bytes.and_then(|bytes| {
                let full_path = if let Some(mp4) = video_mp4_path {
                    mp4
                } else {
                    let save_bytes = full_bytes.as_deref().unwrap_or(&bytes);
                    let ext = detect_img_ext(save_bytes);
                    let fp = cache_dir.join(format!("{safe_stem}.{ext}"));
                    if !fp.is_file() {
                        let _ = std::fs::write(&fp, save_bytes);
                    }
                    fp
                };
                decode_to_egui_thumb(&bytes, is_sticker, full_path)
            });

            let _ = tx.send(BgEvent::MediaReady { key, media });
            ctx.request_repaint();
        });
    }

}

async fn call_llm_once(
    core: &SharedCore,
    ai_cfg: &crate::annual_report::AiProviderConfig,
    magpie_model: Option<&str>,
    sys: &str,
    usr: &str,
    temp: f64,
) -> Result<String, String> {
    match ai_cfg.provider {
        crate::annual_report::AiProviderKind::LocalMagpie => core
            .magpie
            .complete_direct(sys, usr, magpie_model, temp)
            .await
            .map(|(text, _)| text.trim().to_string())
            .map_err(|e| e.to_string()),
        crate::annual_report::AiProviderKind::DeepSeek
        | crate::annual_report::AiProviderKind::CustomOpenAi => {
            crate::annual_report::call_openai_compatible_chat(ai_cfg, sys, usr)
                .await
                .map_err(|e| e.to_string())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_map_reduce_analysis(
    core: &SharedCore,
    tx: &Sender<BgEvent>,
    ctx: &eframe::egui::Context,
    report: &crate::annual_report::AnnualReport,
    ai_cfg: &crate::annual_report::AiProviderConfig,
    magpie_model: Option<&str>,
    self_only: bool,
    cap: usize,
    final_sys: &str,
) -> Result<String, String> {
    let chunks = report.sample_chunks(self_only, cap);
    let total_msgs: usize = chunks.iter().map(|(c, _)| *c).sum();

    // 1 批以内（如 500 / 1000 档或总语料 ≤ 1000 条）：直接单次深度生成
    if chunks.len() <= 1 {
        let usr = if self_only {
            report.format_self_for_llm(cap)
        } else {
            report.format_for_llm(cap)
        };
        return call_llm_once(core, ai_cfg, magpie_model, final_sys, &usr, 0.55).await;
    }

    // 多批（3000 / 5000 档）：Map-Reduce 分段精读 -> 无损提炼阶段档案 -> 终极长文汇总
    let map_sys = if self_only {
        "你是心理行为研究员。请快速精读这一批次【仅用户本人发出】的微信原话，提炼出 550~750 字高密度观察笔记：\n\
         1. 本批核心关注的事（事业/搞钱/感情/兴趣/烦恼）与时间节点；\n\
         2. 暴露出的情绪波动、口头禅、面对不同人的态度差异与潜在盲区；\n\
         3. 原样摘录 6~8 句最具代表性的真实原话（保留日期和对象）。严禁编造，拒绝空话。"
    } else {
        "你是深度人物特稿研究员。请快速精读这一批次微信原话切片，提炼出 550~750 字高密度阶段纪要：\n\
         1. 本批核心事件、时间线转折、事业/生活/消费/情绪主线；\n\
         2. 关键人物的互动张力与关系特征；\n\
         3. 原样摘录 6~8 句最具代表性的真实原话（保留日期和发言人）。严禁编造，拒绝空话。"
    };

    let mut digests: Vec<String> = Vec::with_capacity(chunks.len());
    for (idx, (cnt, body)) in chunks.iter().enumerate() {
        let _ = tx.send(BgEvent::AnnualProgress(format!(
            "Map-Reduce 分段精读第 {}/{} 批（本批 {} 条，总计 {} 条原话）…",
            idx + 1,
            chunks.len(),
            cnt,
            total_msgs
        )));
        ctx.request_repaint();

        let map_usr = format!(
            "周期：{}（{}）\n当前批次：第 {}/{} 批（共 {} 条原话）\n\n{}",
            report.period_label,
            report.scope_title,
            idx + 1,
            chunks.len(),
            cnt,
            body
        );
        let note = call_llm_once(core, ai_cfg, magpie_model, map_sys, &map_usr, 0.35).await?;
        digests.push(format!("=== 第 {}/{} 批精读笔记（{}条原话）===\n{}", idx + 1, chunks.len(), cnt, note));
    }

    let _ = tx.send(BgEvent::AnnualProgress(format!(
        "{} 批分段精读完成（共覆盖 {} 条原话），正在汇总撰写 2000 字+ 终极深度报告…",
        chunks.len(),
        total_msgs
    )));
    ctx.request_repaint();

    let base_stats = if self_only {
        report.format_self_for_llm(0)
    } else {
        report.format_for_llm(0)
    };
    let reduce_usr = format!(
        "{base_stats}\n\n【以下是由 {n} 个批次（累计精读 {total_msgs} 条真实原话）汇总而成的无损精读档案，请据此撰写完整终极深度报告】：\n\n{}",
        digests.join("\n\n"),
        n = chunks.len()
    );
    call_llm_once(core, ai_cfg, magpie_model, final_sys, &reduce_usr, 0.55).await
}

fn detect_img_ext(b: &[u8]) -> &'static str {
    if b.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "png"
    } else if b.starts_with(b"GIF8") {
        "gif"
    } else if b.starts_with(b"RIFF") {
        "webp"
    } else {
        "jpg"
    }
}

fn decode_to_egui_thumb(bytes: &[u8], is_sticker: bool, full_file_path: PathBuf) -> Option<DecodedMediaThumb> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let orig_w = dyn_img.width().max(1);
    let orig_h = dyn_img.height().max(1);
    let max_px = if is_sticker { 128u32 } else { 240u32 };
    let scaled = if orig_w > max_px || orig_h > max_px {
        dyn_img.thumbnail(max_px, max_px)
    } else {
        dyn_img
    };
    let rgba = scaled.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    let color_image = eframe::egui::ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw());

    let max_ui_w = if is_sticker { 108.0_f32 } else { 216.0_f32 };
    let max_ui_h = if is_sticker { 108.0_f32 } else { 220.0_f32 };
    let scale = (max_ui_w / orig_w as f32).min(max_ui_h / orig_h as f32).min(1.0);
    let disp_w = (orig_w as f32 * scale).clamp(52.0, max_ui_w);
    let disp_h = (orig_h as f32 * scale).clamp(52.0, max_ui_h);

    Some(DecodedMediaThumb {
        color_image,
        display_size: [disp_w, disp_h],
        full_file_path,
        is_sticker,
    })
}

fn purge_legacy_demo_entries(memory: &CognitiveMemoryStore) {
    for demo_sid in ["48291038471@chatroom", "wxid_linwei_pm", "59102837465@chatroom"] {
        let _ = memory.ingest_session_messages(demo_sid, "", &[]);
    }
    if let Ok(facts) = memory.list_facts() {
        for f in facts {
            if matches!(f.source_session_id.as_str(), "48291038471@chatroom" | "wxid_linwei_pm" | "59102837465@chatroom") {
                let _ = memory.delete_fact(f.id);
            }
        }
    }
}

fn locate_resources() -> PathBuf {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            dirs.push(p.join("resources"));
            if let Some(gp) = p.parent().and_then(|x| x.parent()) {
                dirs.push(gp.join("resources"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join("resources"));
    }
    dirs.into_iter()
        .find(|p| p.join("wcdb").is_dir() || p.join("key").is_dir())
        .unwrap_or_else(|| PathBuf::from("resources"))
}

fn load_scoped_dossier_blocking(
    core: &SharedCore,
    sess: &SessionSummary,
    cfg: &crate::poster::PosterSummaryConfig,
) -> (Vec<ChatMessage>, crate::group_intel::GroupIntelDossier) {
    let limit = cfg.sample_msg_count.max(500);
    let raw_msgs = match &*core.mode.read() {
        SourceMode::Disconnected => Vec::new(),
        SourceMode::Live(conn) => {
            let archived = match core.warehouse.studio_history(conn, &sess.username, limit) {
                Ok(rows) => rows.unwrap_or_default(),
                Err(error) => {
                    eprintln!("无法读取工作室归档：{error:#}");
                    Vec::new()
                }
            };
            let mut live = conn.fetch_messages_bounded(&sess.username, limit).unwrap_or_default();
            live.extend(archived);
            live.sort_by_key(|m| (m.create_time, m.local_id));
            live.dedup_by_key(|m| (m.create_time, m.local_id));
            live
        }
    };
    let (scoped_msgs, scope_lbl, used_fb) = crate::group_intel::filter_messages_by_scope(
        &raw_msgs,
        cfg.time_scope,
        cfg.sample_msg_count,
    );
    let dossier = crate::group_intel::analyze_group_intel(&sess.display_name, &scoped_msgs, scope_lbl, used_fb);
    (scoped_msgs, dossier)
}

