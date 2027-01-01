use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::State;
use tracememo_core::demo::{demo_messages, demo_sessions};
use tracememo_core::discovery::{discover_accounts_in_root, discover_xwechat_roots};
use tracememo_core::key_store::auto_extract_and_save_db_key;
use tracememo_core::wcdb_ffi::WcdbConnection;
use tracememo_core::{
    ChatMessage, DbConnectionStatus, KeyExtractOutcome, SessionSummary, WechatAccountCandidate,
};
use tracememo_magpie::{AskWechatResponse, MagpieStatus};
use tracememo_memory::{
    CognitiveMemoryStats, EpisodicEvidence, MemoryFactKind, RamTelemetry, SemanticFact,
};

use crate::state::{AppState, DataBackend};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryResponse {
    pub roots: Vec<String>,
    pub accounts: Vec<WechatAccountCandidate>,
}

#[tauri::command]
pub async fn scan_wechat_accounts(
    custom_root: Option<String>,
    state: State<'_, AppState>,
) -> Result<DiscoveryResponse, String> {
    let roots: Vec<PathBuf> = if let Some(r) = custom_root.filter(|s| !s.trim().is_empty()) {
        vec![PathBuf::from(r.trim())]
    } else {
        discover_xwechat_roots()
    };
    let mut accounts = Vec::new();
    for root in &roots {
        accounts.extend(discover_accounts_in_root(root, &state.vault));
    }
    Ok(DiscoveryResponse {
        roots: roots.iter().map(|p| p.to_string_lossy().to_string()).collect(),
        accounts,
    })
}

#[tauri::command]
pub async fn extract_wechat_key(
    account_root: String,
    state: State<'_, AppState>,
) -> Result<KeyExtractOutcome, String> {
    let resource_root = state.resource_root.clone();
    let root_path = PathBuf::from(account_root);
    auto_extract_and_save_db_key(&resource_root, &root_path, &state.vault, Duration::from_secs(18))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn connect_wechat_account(
    account_root: String,
    manual_hex_key: Option<String>,
    state: State<'_, AppState>,
) -> Result<DbConnectionStatus, String> {
    let root_path = PathBuf::from(&account_root);
    if let Some(k) = manual_hex_key.filter(|s| !s.trim().is_empty()) {
        state.vault.save_key(&root_path, &k).map_err(|e| e.to_string())?;
    }
    let key = state
        .vault
        .load_key(&root_path)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "尚未保存该账号的数据库密钥，请先点击「自动提取微信密钥」".to_string())?;

    let conn = WcdbConnection::open(&state.resource_root, &root_path, &key)
        .map_err(|e| e.to_string())?;
    let sessions = conn.fetch_sessions().map_err(|e| e.to_string())?;
    let session_count = sessions.len();
    let wxid = conn.wxid.clone();

    state.ram.trim_all();
    state.ram.cache_sessions(sessions);
    *state.backend.write() = DataBackend::Live(Arc::new(conn));

    Ok(DbConnectionStatus {
        connected: true,
        demo_mode: false,
        account_root: Some(account_root),
        wxid: Some(wxid),
        nickname: None,
        session_count,
        message_hint: format!("已连接本地微信 4.x 数据库（共 {session_count} 个会话）"),
    })
}

#[tauri::command]
pub async fn activate_demo_mode(state: State<'_, AppState>) -> Result<DbConnectionStatus, String> {
    let sessions = demo_sessions();
    state.ram.trim_all();
    state.ram.cache_sessions(sessions.clone());
    for s in &sessions {
        let msgs = demo_messages(&s.username);
        state.ram.put_message_page(format!("msg:{}:200", s.username), &msgs);
        let _ = state.memory.ingest_session_messages(&s.username, &s.display_name, &msgs);
    }
    let _ = state.memory.upsert_fact(
        MemoryFactKind::PersonProfile,
        "父亲饮食禁忌",
        "父亲对海鲜过敏，家庭聚餐需选择清淡粤菜馆，避免虾蟹",
        "59102837465@chatroom",
        "家庭出游与周末安排",
        302,
        0.95,
    );
    let _ = state.memory.upsert_fact(
        MemoryFactKind::Commitment,
        "TraceMemo-RS v1.0 评审会议",
        "下周二下午三点在深圳南山科技园 B 座 1203 室评审，需携带 Electron 与 Rust 内存对比数据",
        "wxid_linwei_pm",
        "林薇（产品负责人）",
        203,
        0.90,
    );
    *state.backend.write() = DataBackend::Demo;

    Ok(DbConnectionStatus {
        connected: true,
        demo_mode: true,
        account_root: Some("内置演练数据集 (Demo)".to_string()),
        wxid: Some("wxid_demo_user".to_string()),
        nickname: Some("演练账号".to_string()),
        session_count: sessions.len(),
        message_hint: "已载入演练会话并自动构建三层 AI 记忆索引，可直接测试检索与 Magpie 问答".to_string(),
    })
}

#[tauri::command]
pub async fn list_sessions(state: State<'_, AppState>) -> Result<Vec<SessionSummary>, String> {
    if let Some(cached) = state.ram.get_cached_sessions() {
        return Ok(cached);
    }
    let live_conn = match &*state.backend.read() {
        DataBackend::Disconnected => return Ok(Vec::new()),
        DataBackend::Demo => {
            let s = demo_sessions();
            state.ram.cache_sessions(s.clone());
            return Ok(s);
        }
        DataBackend::Live(c) => Arc::clone(c),
    };
    let sessions = live_conn.fetch_sessions().map_err(|e| e.to_string())?;
    state.ram.cache_sessions(sessions.clone());
    Ok(sessions)
}

#[tauri::command]
pub async fn get_session_messages(
    session_id: String,
    session_name: String,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<Vec<ChatMessage>, String> {
    let lim = limit.unwrap_or(200).clamp(20, 2000);
    let cache_key = format!("msg:{session_id}:{lim}");
    if let Some(hit) = state.ram.get_message_page(&cache_key) {
        return Ok(hit);
    }

    let messages = match &*state.backend.read() {
        DataBackend::Disconnected => Vec::new(),
        DataBackend::Demo => demo_messages(&session_id),
        DataBackend::Live(conn) => Arc::clone(conn)
            .fetch_messages_bounded(&session_id, lim)
            .map_err(|e| e.to_string())?,
    };
    state.ram.put_message_page(cache_key, &messages);
    let _ = state.memory.ingest_session_messages(&session_id, &session_name, &messages);
    Ok(messages)
}

#[tauri::command]
pub async fn index_sessions_for_memory(
    max_sessions: Option<usize>,
    state: State<'_, AppState>,
) -> Result<CognitiveMemoryStats, String> {
    let sessions = list_sessions(state.clone()).await?;
    let cap = max_sessions.unwrap_or(40).clamp(1, 200);
    for s in sessions.into_iter().take(cap) {
        let _ = get_session_messages(s.username, s.display_name, Some(300), state.clone()).await;
    }
    Ok(state.memory.stats())
}

#[tauri::command]
pub async fn search_chat_archive(
    query: String,
    state: State<'_, AppState>,
) -> Result<Vec<EpisodicEvidence>, String> {
    state
        .memory
        .search_episodic_evidence(&query, 25)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_magpie_status(state: State<'_, AppState>) -> Result<MagpieStatus, String> {
    Ok(state.magpie.inspect_status().await)
}

#[tauri::command]
pub async fn wake_magpie_gateway(state: State<'_, AppState>) -> Result<MagpieStatus, String> {
    let (status, _) = state
        .magpie
        .ensure_gateway_running()
        .await
        .map_err(|e| e.to_string())?;
    Ok(status)
}

#[tauri::command]
pub async fn ask_wechat_ai(
    question: String,
    model: Option<String>,
    extract_long_term: bool,
    state: State<'_, AppState>,
) -> Result<AskWechatResponse, String> {
    state
        .magpie
        .ask_with_memory(&state.memory, &question, model.as_deref(), extract_long_term)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDashboard {
    pub ram: RamTelemetry,
    pub cognitive: CognitiveMemoryStats,
    pub facts: Vec<SemanticFact>,
}

#[tauri::command]
pub async fn get_memory_dashboard(state: State<'_, AppState>) -> Result<MemoryDashboard, String> {
    Ok(MemoryDashboard {
        ram: state.ram.telemetry(),
        cognitive: state.memory.stats(),
        facts: state.memory.list_facts().map_err(|e| e.to_string())?,
    })
}

#[tauri::command]
pub async fn update_ram_budget(budget_mb: u64, state: State<'_, AppState>) -> Result<RamTelemetry, String> {
    state.ram.set_budget_mb(budget_mb);
    Ok(state.ram.telemetry())
}

#[tauri::command]
pub async fn trim_ram_cache(state: State<'_, AppState>) -> Result<RamTelemetry, String> {
    state.ram.trim_all();
    Ok(state.ram.telemetry())
}

#[tauri::command]
pub async fn toggle_pin_fact(id: i64, state: State<'_, AppState>) -> Result<Vec<SemanticFact>, String> {
    state.memory.toggle_pin_fact(id).map_err(|e| e.to_string())?;
    state.memory.list_facts().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_memory_fact(id: i64, state: State<'_, AppState>) -> Result<Vec<SemanticFact>, String> {
    state.memory.delete_fact(id).map_err(|e| e.to_string())?;
    state.memory.list_facts().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn clear_working_memory(state: State<'_, AppState>) -> Result<CognitiveMemoryStats, String> {
    state.memory.working.clear();
    Ok(state.memory.stats())
}
