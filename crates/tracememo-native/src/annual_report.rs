use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{anyhow, Result};
use chrono::{Datelike, Local, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use tracememo_core::wcdb_ffi::WcdbConnection;
use tracememo_core::{ParsedMessageBody, SessionSummary};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiProviderKind {
    DeepSeek,
    CustomOpenAi,
    LocalMagpie,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiProviderConfig {
    pub provider: AiProviderKind,
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    /// DeepSeek V4.1 Flash / V4 Pro 思考模式开关
    pub enable_thinking: bool,
    /// true = 超详细深度长文（2000字+）；false = 精炼版（800字）
    pub deep_mode: bool,
    /// 送给 AI 的原话采样上限：90(精炼) / 260(深度) / 1000(极限全析)
    pub max_samples: usize,
}

impl Default for AiProviderConfig {
    fn default() -> Self {
        Self {
            provider: AiProviderKind::DeepSeek,
            api_key: String::new(),
            base_url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-flash".into(),
            enable_thinking: true,
            deep_mode: true,
            max_samples: 1000,
        }
    }
}

impl AiProviderConfig {
    pub fn load(app_data_dir: &Path) -> Self {
        let mut cfg: Self = fs::read_to_string(app_data_dir.join("ai_provider_config.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // 自动把已下线的旧版 deepseek-chat / deepseek-reasoner 迁移到最新 DeepSeek V4.1 Flash
        if cfg.provider == AiProviderKind::DeepSeek
            && matches!(cfg.model.trim(), "" | "deepseek-chat" | "deepseek-reasoner" | "deepseek-v3" | "deepseek-r1")
        {
            cfg.model = "deepseek-flash".into();
        }
        cfg
    }

    pub fn save(&self, app_data_dir: &Path) {
        let _ = fs::create_dir_all(app_data_dir);
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(app_data_dir.join("ai_provider_config.json"), json);
        }
    }
}

/// 纯 Rust 直连 DeepSeek / 任意 OpenAI 兼容接口（普通用户填入 API Key 即可秒用，无需 Magpie）
pub async fn call_openai_compatible_chat(
    cfg: &AiProviderConfig,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String> {
    let key = cfg.api_key.trim();
    if key.is_empty() {
        return Err(anyhow!(
            "请先在上方填入 DeepSeek API Key（可在 platform.deepseek.com 获取），或切换到「本机 Magpie」"
        ));
    }
    let base = if cfg.provider == AiProviderKind::DeepSeek {
        "https://api.deepseek.com/v1"
    } else {
        cfg.base_url.trim().trim_end_matches('/')
    };
    let endpoint = if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    };
    let model = if cfg.model.trim().is_empty() {
        "deepseek-flash"
    } else {
        cfg.model.trim()
    };

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()?;
    let mut body = serde_json::json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ],
        "stream": false
    });
    if cfg.provider == AiProviderKind::DeepSeek && cfg.enable_thinking {
        body["thinking"] = serde_json::json!({ "type": "enabled" });
    } else {
        body["temperature"] = serde_json::json!(0.65);
    }

    let resp = client
        .post(&endpoint)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow!("连接 AI 接口失败：{e}"))?;

    let status = resp.status();
    let raw = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let brief: String = raw.chars().take(180).collect();
        return Err(anyhow!("AI 接口返回错误 ({status})：{brief}"));
    }
    let v: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| anyhow!("解析 AI 响应失败：{e}"))?;
    let content = v["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    if content.is_empty() {
        return Err(anyhow!("AI 返回内容为空，请检查模型名或额度"));
    }
    Ok(content)
}

use crate::group_intel::extract_top_keywords;
use crate::poster::{render_svg_to_poster, RenderedPoster};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportPeriod {
    ThisWeek,
    ThisMonth,
    ThisYear,
    CustomYear,
    FullPrivateHistory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnualScope {
    AllFriendsOnly,
    AllWechat,
    SingleFriend,
    SingleGroup,
}

impl AnnualScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::AllFriendsOnly => "仅好友私聊（不含群）",
            Self::AllWechat => "全部微信（含群聊）",
            Self::SingleFriend => "单个好友",
            Self::SingleGroup => "单个群聊",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnualTheme {
    MidnightStar,
    PaperReceipt,
    EmeraldFresh,
}

impl AnnualTheme {
    pub fn label(self) -> &'static str {
        match self {
            Self::MidnightStar => "暗夜星光",
            Self::PaperReceipt => "纸上往来 · 年度票据",
            Self::EmeraldFresh => "清风翠竹",
        }
    }
}

/// 纯「我本人」发言画像（仅从 is_self == true 的记录统计，用于「自我深度剖析」）
#[derive(Debug, Clone, Default)]
pub struct SelfPortraitStats {
    pub self_text_msgs: usize,
    pub self_total_chars: usize,
    pub avg_chars_per_msg: f32,
    pub question_msgs: usize,
    pub exclaim_msgs: usize,
    pub self_night_msgs: usize,
    pub self_stickers: usize,
    /// 仅统计我自己说的话提取的高频口头禅
    pub self_keywords: Vec<(String, usize)>,
    /// 面对不同对象的话量与平均句长：(对象名, 我发条数, 平均字数)
    pub peer_styles: Vec<(String, usize, f32)>,
    /// 仅包含我本人发言的高信号原话切片
    pub self_samples: Vec<String>,
}

/// 双人关系专属深度统计（仅「单个好友」模式自动激活）
#[derive(Debug, Clone, Default)]
pub struct DuoRelationStats {
    pub peer_name: String,
    /// 综合默契度评分（0~100）
    pub affinity_score: u32,
    /// 沉默超过 6 小时后的主动破冰次数：(我主动, 对方主动)
    pub my_initiations: usize,
    pub peer_initiations: usize,
    /// 平均回复时长（秒，只统计 120 分钟内的有效接话）
    pub my_avg_reply_secs: f32,
    pub peer_avg_reply_secs: f32,
    pub my_stickers: usize,
    pub peer_stickers: usize,
    pub good_morning_cnt: usize,
    pub good_night_cnt: usize,
}

#[derive(Debug, Clone)]
pub struct AnnualReport {
    pub period: ReportPeriod,
    pub period_label: String,
    pub year: i32,
    pub scope_title: String,
    pub is_global: bool,
    pub scanned_sessions: usize,
    pub total_messages: usize,
    pub sent_messages: usize,
    pub received_messages: usize,
    pub total_chars: usize,
    pub active_days: usize,
    /// 最长连续不断聊天天数（Streak）
    pub max_streak_days: usize,
    /// 双向互动标签（如「双向奔赴」「主动发起者」「温暖倾听者」）
    pub reciprocity_label: String,
    pub weekend_messages: usize,
    pub monthly_counts: [usize; 12],
    /// 周一(0) ~ 周日(6) 分布，供「本周总结」展示 7 天节奏
    pub weekday_counts: [usize; 7],
    pub hourly_counts: [usize; 24],
    pub night_owl_count: usize,
    pub busiest_day: Option<(String, usize)>,
    pub first_msg: Option<(String, String, String)>,
    pub latest_night_msg: Option<(String, String, String)>,
    /// (文字, 图片, 表情, 语音, 视频, 链接/其他)
    pub type_counts: [usize; 6],
    /// (名称, 总数, 我发/图片, 对方发)
    pub top_rank: Vec<(String, usize, usize, usize)>,
    pub top_keywords: Vec<(String, usize)>,
    pub persona_title: String,
    pub persona_desc: String,
    /// 单个好友模式下的双人关系专属统计
    pub duo: Option<DuoRelationStats>,
    /// 纯「我本人」发言画像，用于深度自我剖析
    pub self_portrait: SelfPortraitStats,
    /// 按时间轴打分采样的代表性真实原话，供 AI 深度分析使用
    pub ai_samples: Vec<String>,
    pub ai_commentary: String,
    /// AI 深度自我剖析报告（独立于年度总结）
    pub self_ai_analysis: String,
}

impl Default for AnnualReport {
    fn default() -> Self {
        Self {
            period: ReportPeriod::CustomYear,
            period_label: String::new(),
            year: 2026,
            scope_title: String::new(),
            is_global: true,
            scanned_sessions: 0,
            total_messages: 0,
            sent_messages: 0,
            received_messages: 0,
            total_chars: 0,
            active_days: 0,
            max_streak_days: 0,
            reciprocity_label: String::new(),
            weekend_messages: 0,
            monthly_counts: [0; 12],
            weekday_counts: [0; 7],
            hourly_counts: [0; 24],
            night_owl_count: 0,
            busiest_day: None,
            first_msg: None,
            latest_night_msg: None,
            type_counts: [0; 6],
            top_rank: Vec::new(),
            top_keywords: Vec::new(),
            persona_title: String::new(),
            persona_desc: String::new(),
            duo: None,
            self_portrait: SelfPortraitStats::default(),
            ai_samples: Vec::new(),
            ai_commentary: String::new(),
            self_ai_analysis: String::new(),
        }
    }
}

impl AnnualReport {
    pub fn format_for_llm(&self, max_samples: usize) -> String {
        let peak_m = self
            .monthly_counts
            .iter()
            .enumerate()
            .max_by_key(|(_, &c)| c)
            .map(|(i, c)| format!("{}月（{}条）", i + 1, c))
            .unwrap_or_else(|| "-".into());
        let peak_h = self
            .hourly_counts
            .iter()
            .enumerate()
            .max_by_key(|(_, &c)| c)
            .map(|(h, c)| format!("{h:02}:00（{c}条）"))
            .unwrap_or_else(|| "-".into());
        let monthly_line: String = self
            .monthly_counts
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{}月:{c}", i + 1))
            .collect::<Vec<_>>()
            .join(" | ");
        let kws: Vec<String> = self
            .top_keywords
            .iter()
            .take(22)
            .map(|(w, c)| format!("{w}({c})"))
            .collect();
        let top8: Vec<String> = self
            .top_rank
            .iter()
            .take(8)
            .map(|(n, c, s, r)| format!("{n}({c}条, 我发{s}/对方{r})"))
            .collect();
        let mut text = format!(
            "年份：{} 年\n统计范围：{}\n总消息：{} 条（发出 {} / 收到 {}，互动节奏：{}），总字数约 {} 字，活跃 {} 天，最长连续不断联 {} 天\n\
             全年 12 个月明细：{monthly_line}\n\
             最忙月份：{peak_m}；最活跃时段：{peak_h}；深夜（23:00-05:00）消息：{} 条；周末消息：{} 条\n\
             消息形态：文字 {} / 图片 {} / 表情包 {} / 语音 {} / 视频 {}\n\
             单日峰值：{}\n本地初评人设：{}（{}）\n年度联系 Top 8：{}\n年度高频热词：{}",
            self.year,
            self.scope_title,
            self.total_messages,
            self.sent_messages,
            self.received_messages,
            self.reciprocity_label,
            self.total_chars,
            self.active_days,
            self.max_streak_days,
            self.night_owl_count,
            self.weekend_messages,
            self.type_counts[0],
            self.type_counts[1],
            self.type_counts[2],
            self.type_counts[3],
            self.type_counts[4],
            self.busiest_day
                .as_ref()
                .map(|(d, c)| format!("{d}（{c}条）"))
                .unwrap_or_else(|| "-".into()),
            self.persona_title,
            self.persona_desc,
            top8.join("、"),
            kws.join("、"),
        );
        if let Some((t, who, msg)) = &self.first_msg {
            text.push_str(&format!("\n新年第一句：[{t}] {who}: {msg}"));
        }
        if let Some((t, who, msg)) = &self.latest_night_msg {
            text.push_str(&format!("\n最晚深夜记忆：[{t}] {who}: {msg}"));
        }
        if let Some(d) = &self.duo {
            text.push_str(&format!(
                "\n【双人关系档案（与 {}）】默契度 {} 分 | 主动破冰：我 {} 次 vs 对方 {} 次 | 平均回复：我 {} vs 对方 {} | 表情包 PK：我 {} 张 vs 对方 {} 张 | 早安 {} 次 / 晚安 {} 次",
                d.peer_name,
                d.affinity_score,
                d.my_initiations,
                d.peer_initiations,
                fmt_reply_secs(d.my_avg_reply_secs),
                fmt_reply_secs(d.peer_avg_reply_secs),
                d.my_stickers,
                d.peer_stickers,
                d.good_morning_cnt,
                d.good_night_cnt
            ));
        }
        if max_samples > 0 && !self.ai_samples.is_empty() {
            let cap = max_samples.clamp(50, 1000);
            let mut chosen: Vec<&str> = Vec::new();
            let mut chars_acc = 0usize;
            for s in self.ai_samples.iter().take(cap) {
                let c = s.chars().count();
                if chars_acc + c > 64_000 {
                    break;
                }
                chars_acc += c;
                chosen.push(s.as_str());
            }
            text.push_str(&format!(
                "\n\n【高信号真实聊天原话切片（共 {} 条，约 {} 字，按时间轴与信息密度精选）】：\n",
                chosen.len(),
                chars_acc
            ));
            for s in chosen {
                text.push_str("- ");
                text.push_str(s);
                text.push('\n');
            }
        }
        text
    }

    /// 按安全上下文窗口（每批 ≤ 1000 条且 ≤ 64,000 字）切分原话切片，用于 Map-Reduce 分批精读
    pub fn sample_chunks(&self, self_only: bool, max_samples: usize) -> Vec<(usize, String)> {
        let src = if self_only {
            &self.self_portrait.self_samples
        } else {
            &self.ai_samples
        };
        let cap = max_samples.clamp(50, 5000);
        let mut chunks: Vec<(usize, String)> = Vec::new();
        let mut cur = String::new();
        let mut cur_cnt = 0usize;
        let mut cur_chars = 0usize;
        for s in src.iter().take(cap) {
            let c = s.chars().count();
            if cur_cnt > 0 && (cur_cnt >= 1000 || cur_chars + c > 64_000) {
                chunks.push((cur_cnt, std::mem::take(&mut cur)));
                cur_cnt = 0;
                cur_chars = 0;
            }
            cur.push_str("- ");
            cur.push_str(s);
            cur.push('\n');
            cur_cnt += 1;
            cur_chars += c;
        }
        if cur_cnt > 0 {
            chunks.push((cur_cnt, cur));
        }
        chunks
    }

    /// 专门打包「只属于我本人」的发言数据与原话切片，供 AI 做深度自我剖析
    pub fn format_self_for_llm(&self, max_samples: usize) -> String {
        let sp = &self.self_portrait;
        let q_rate = sp.question_msgs as f32 / sp.self_text_msgs.max(1) as f32 * 100.0;
        let e_rate = sp.exclaim_msgs as f32 / sp.self_text_msgs.max(1) as f32 * 100.0;
        let sent_ratio = self.sent_messages as f32 / self.total_messages.max(1) as f32 * 100.0;
        let kws: Vec<String> = sp
            .self_keywords
            .iter()
            .take(20)
            .map(|(w, c)| format!("{w}({c})"))
            .collect();
        let styles: Vec<String> = sp
            .peer_styles
            .iter()
            .take(8)
            .map(|(n, c, avg)| format!("{n}(我发{c}条, 均长{avg:.1}字)"))
            .collect();
        let mut out = format!(
            "周期：{}（{}）\n\
             【我本人的发言行为指纹】\n\
             - 我共发出 {} 条消息（占总互动 {:.1}%），其中文字 {} 条、表情包 {} 张、深夜(23:00-05:00)主动发言 {} 条\n\
             - 累计输出约 {} 字，平均每条文字 {:.1} 字\n\
             - 提问倾向：{:.1}% 的发言含问号（{}条）；情绪外放度：{:.1}% 含感叹号（{}条）\n\
             - 活跃 {} 天，最长连续聊天 {} 天，互动节奏：{}\n\
             - 我自己的高频口头禅：{}\n\
             - 面对不同人的表达切换（多面人格参考）：{}",
            self.period_label,
            self.scope_title,
            self.sent_messages,
            sent_ratio,
            sp.self_text_msgs,
            sp.self_stickers,
            sp.self_night_msgs,
            sp.self_total_chars,
            sp.avg_chars_per_msg,
            q_rate,
            sp.question_msgs,
            e_rate,
            sp.exclaim_msgs,
            self.active_days,
            self.max_streak_days,
            self.reciprocity_label,
            if kws.is_empty() { "样本不足".into() } else { kws.join("、") },
            if styles.is_empty() { "单会话模式".into() } else { styles.join("；") },
        );
        if max_samples > 0 && !sp.self_samples.is_empty() {
            let cap = max_samples.clamp(50, 1000);
            let mut chosen: Vec<&str> = Vec::new();
            let mut chars_acc = 0usize;
            for s in sp.self_samples.iter().take(cap) {
                let c = s.chars().count();
                if chars_acc + c > 64_000 {
                    break;
                }
                chars_acc += c;
                chosen.push(s.as_str());
            }
            out.push_str(&format!(
                "\n\n【以下全部是「我本人亲口发出」的高信号真实原话（共 {} 条，约 {} 字，不含他人发言）】：\n",
                chosen.len(),
                chars_acc
            ));
            for s in chosen {
                out.push_str("- ");
                out.push_str(s);
                out.push('\n');
            }
        }
        out
    }
}

/// 纯 Rust 低内存流式扫描：逐会话统计后立即释放消息向量，4GB 内存普通笔记本也可流畅跑完
pub fn build_annual_report(
    conn: &WcdbConnection,
    period: ReportPeriod,
    year: i32,
    scope: AnnualScope,
    target_session: Option<&SessionSummary>,
    all_sessions: &[SessionSummary],
    on_progress: impl Fn(String),
) -> Result<AnnualReport> {
    let now = Local::now();
    let (start_ts, end_ts, period_label, eff_year) = match period {
        ReportPeriod::ThisWeek => {
            let days_from_mon = now.weekday().num_days_from_monday() as i64;
            let mon_date = now.date_naive() - chrono::Duration::days(days_from_mon);
            let sun_date = mon_date + chrono::Duration::days(6);
            let start = Local
                .from_local_datetime(&mon_date.and_hms_opt(0, 0, 0).unwrap())
                .single()
                .map(|d| d.timestamp())
                .unwrap_or(0);
            let end = start + 7 * 86_400;
            let lbl = format!(
                "本周 ({}.{:02}–{}.{:02})",
                mon_date.month(),
                mon_date.day(),
                sun_date.month(),
                sun_date.day()
            );
            (start, end, lbl, now.year())
        }
        ReportPeriod::ThisMonth => {
            let start = Local
                .with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
                .single()
                .map(|d| d.timestamp())
                .unwrap_or(0);
            let (ny, nm) = if now.month() == 12 {
                (now.year() + 1, 1)
            } else {
                (now.year(), now.month() + 1)
            };
            let end = Local
                .with_ymd_and_hms(ny, nm, 1, 0, 0, 0)
                .single()
                .map(|d| d.timestamp())
                .unwrap_or(i64::MAX);
            (start, end, format!("{}年{}月 本月", now.year(), now.month()), now.year())
        }
        ReportPeriod::ThisYear => {
            let y = now.year();
            let start = Local.with_ymd_and_hms(y, 1, 1, 0, 0, 0).single().map(|d| d.timestamp()).unwrap_or(0);
            let end = Local.with_ymd_and_hms(y + 1, 1, 1, 0, 0, 0).single().map(|d| d.timestamp()).unwrap_or(i64::MAX);
            (start, end, format!("{y} 本年"), y)
        }
        ReportPeriod::CustomYear => {
            let start = Local.with_ymd_and_hms(year, 1, 1, 0, 0, 0).single().map(|d| d.timestamp()).unwrap_or(0);
            let end = Local.with_ymd_and_hms(year + 1, 1, 1, 0, 0, 0).single().map(|d| d.timestamp()).unwrap_or(i64::MAX);
            (start, end, format!("{year} 全年"), year)
        }
        ReportPeriod::FullPrivateHistory => (1, i64::MAX, "全量私聊历史".into(), now.year()),
    };

    let is_system_session = |s: &SessionSummary| -> bool {
        s.username.starts_with("gh_")
            || s.username.starts_with("weixin")
            || s.username.contains("filehelper")
            || s.username.contains("newsapp")
            || s.username.contains("fmessage")
            || s.username.contains("medianote")
            || s.username.contains("floatbottle")
    };

    let (is_global, scope_title, targets): (bool, String, Vec<SessionSummary>) = match scope {
        AnnualScope::SingleFriend => {
            let s = target_session.ok_or_else(|| anyhow::anyhow!("请先选择要统计的好友"))?;
            (false, format!("与 {} · {period_label}记忆", s.display_name), vec![s.clone()])
        }
        AnnualScope::SingleGroup => {
            let s = target_session.ok_or_else(|| anyhow::anyhow!("请先选择要统计的群聊"))?;
            (false, format!("{} · {period_label}盘点", s.display_name), vec![s.clone()])
        }
        AnnualScope::AllFriendsOnly => {
            let list: Vec<SessionSummary> = all_sessions
                .iter()
                .filter(|s| {
                    !s.is_group
                        && !s.username.ends_with("@chatroom")
                        && !is_system_session(s)
                        && (s.last_timestamp == 0 || s.last_timestamp >= start_ts)
                })
                .cloned()
                .collect();
            (true, format!("{period_label} · 好友私聊总结"), list)
        }
        AnnualScope::AllWechat => {
            let list: Vec<SessionSummary> = all_sessions
                .iter()
                .filter(|s| !is_system_session(s) && (s.last_timestamp == 0 || s.last_timestamp >= start_ts))
                .cloned()
                .collect();
            (true, format!("{period_label} · 全部微信总结"), list)
        }
    };

    let mut report = AnnualReport {
        period,
        period_label,
        year: eff_year,
        scope_title,
        is_global,
        scanned_sessions: targets.len(),
        ..Default::default()
    };

    let mut day_counts: HashMap<String, usize> = HashMap::new();
    let mut rank_map: HashMap<String, (usize, usize, usize)> = HashMap::new();
    let mut sampled_texts: Vec<String> = Vec::new();
    // 自适应高密度采样上限：本周/本月单月最多采 5000 条，全年每月最多采 420 条（总计最高 ~5000 条，供分批精读）
    let bucket_cap: usize = match period {
        ReportPeriod::ThisWeek | ReportPeriod::ThisMonth => 5000,
        ReportPeriod::ThisYear | ReportPeriod::CustomYear | ReportPeriod::FullPrivateHistory => 420,
    };
    let mut monthly_samples: [Vec<(usize, String)>; 12] = Default::default();
    // 纯「我本人」发言采样器（用于深度自我剖析，严格排除他人发言）
    let mut self_sampled_texts: Vec<String> = Vec::new();
    let mut self_monthly_samples: [Vec<(usize, String)>; 12] = Default::default();
    let mut self_peer_chars: HashMap<String, (usize, usize)> = HashMap::new();
    let mut first_ts = i64::MAX;
    let mut latest_night_score: i32 = -1;
    // 双人关系追踪器（仅 SingleFriend 启用）
    let mut duo_acc = (scope == AnnualScope::SingleFriend).then(|| DuoRelationStats {
        peer_name: target_session.map(|s| s.display_name.clone()).unwrap_or_default(),
        ..Default::default()
    });
    let (mut prev_ts, mut prev_is_self): (Option<i64>, Option<bool>) = (None, None);
    let (mut my_reply_sum, mut my_reply_n, mut peer_reply_sum, mut peer_reply_n) = (0.0f64, 0usize, 0.0f64, 0usize);

    let total_targets = targets.len().max(1);

    for (idx, sess) in targets.iter().enumerate() {
        if idx % 5 == 0 || !is_global {
            on_progress(format!(
                "正在扫描 {} 记录 ({}/{}) · {}…",
                report.period_label,
                idx + 1,
                total_targets,
                trunc(&sess.display_name, 12)
            ));
        }
        let msgs = conn
            .fetch_messages_in_time_range(&sess.username, start_ts, end_ts)
            .unwrap_or_default();

        for m in msgs {
            if m.create_time < start_ts || m.create_time >= end_ts {
                continue;
            }
            if m.message_type == 10000 || m.message_type == 10002 {
                continue;
            }
            report.total_messages += 1;
            if m.is_self {
                report.sent_messages += 1;
            } else {
                report.received_messages += 1;
            }

            let rank_key = if is_global {
                sess.display_name.clone()
            } else if m.sender_name.trim().is_empty() {
                if m.is_self { "我".into() } else { "对方".into() }
            } else {
                m.sender_name.clone()
            };
            let entry = rank_map.entry(rank_key.clone()).or_insert((0, 0, 0));
            entry.0 += 1;
            if m.is_self {
                entry.1 += 1;
            } else {
                entry.2 += 1;
            }

            if let Some(dt) = Local.timestamp_opt(m.create_time, 0).single() {
                let mi = (dt.month().saturating_sub(1) as usize).min(11);
                let wi = dt.weekday().num_days_from_monday() as usize;
                let hi = (dt.hour() as usize).min(23);
                report.monthly_counts[mi] += 1;
                report.weekday_counts[wi.min(6)] += 1;
                report.hourly_counts[hi] += 1;
                let day_str = dt.format("%Y-%m-%d").to_string();
                *day_counts.entry(day_str).or_insert(0) += 1;
                if matches!(dt.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun) {
                    report.weekend_messages += 1;
                }

                let is_night = hi >= 23 || hi < 5;
                if is_night {
                    report.night_owl_count += 1;
                    if m.is_self {
                        report.self_portrait.self_night_msgs += 1;
                    }
                }
                if m.is_self && matches!(m.parsed, ParsedMessageBody::Sticker { .. }) {
                    report.self_portrait.self_stickers += 1;
                }

                if let ParsedMessageBody::Text { ref text } = m.parsed {
                    let clean = text.trim();
                    let char_cnt = clean.chars().count();
                    report.total_chars += char_cnt;
                    if m.is_self && char_cnt >= 1 {
                        report.self_portrait.self_text_msgs += 1;
                        report.self_portrait.self_total_chars += char_cnt;
                        if clean.contains('？') || clean.contains('?') {
                            report.self_portrait.question_msgs += 1;
                        }
                        if clean.contains('！') || clean.contains('!') {
                            report.self_portrait.exclaim_msgs += 1;
                        }
                        let pe = self_peer_chars.entry(sess.display_name.clone()).or_insert((0, 0));
                        pe.0 += 1;
                        pe.1 += char_cnt;
                        if self_sampled_texts.len() < 6000 && char_cnt >= 2 && !clean.starts_with("http") {
                            self_sampled_texts.push(clean.chars().take(80).collect());
                        }
                        if (10..=180).contains(&char_cnt)
                            && !clean.starts_with("http")
                            && !clean.contains("撤回了一条消息")
                            && !clean.contains("拍了拍")
                        {
                            let mut sc = char_cnt.min(70);
                            if is_night { sc += 25; }
                            if clean.contains('我') || clean.contains("感觉") || clean.contains("觉得") || clean.contains('想') {
                                sc += 18;
                            }
                            if clean.contains('？') || clean.contains('！') || clean.contains('，') {
                                sc += 10;
                            }
                            let snippet = format!(
                                "[{} → {}] {}",
                                dt.format("%m-%d %H:%M"),
                                trunc(&sess.display_name, 8),
                                trunc(&clean.replace('\n', " "), 95)
                            );
                            let sb = &mut self_monthly_samples[mi];
                            if sb.len() < bucket_cap {
                                sb.push((sc, snippet));
                            } else if let Some((min_i, &(min_s, _))) =
                                sb.iter().enumerate().min_by_key(|(_, x)| x.0)
                            {
                                if sc > min_s {
                                    sb[min_i] = (sc, snippet);
                                }
                            }
                        }
                    }
                    if m.create_time < first_ts && char_cnt >= 2 {
                        first_ts = m.create_time;
                        report.first_msg = Some((
                            dt.format("%m月%d日 %H:%M").to_string(),
                            rank_key.clone(),
                            trunc(&clean.replace('\n', " "), 42),
                        ));
                    }
                    if is_night && char_cnt >= 3 {
                        // 越接近凌晨 04:59 分数越高（00:00=60..04:59=359, 23:00=0..59）
                        let score = if hi < 5 {
                            (hi as i32 + 1) * 60 + dt.minute() as i32
                        } else {
                            dt.minute() as i32
                        };
                        if score > latest_night_score {
                            latest_night_score = score;
                            report.latest_night_msg = Some((
                                dt.format("%m月%d日 %H:%M").to_string(),
                                rank_key.clone(),
                                trunc(&clean.replace('\n', " "), 42),
                            ));
                        }
                    }
                    // 限制词频采样上限以控制内存 < 4MB
                    if sampled_texts.len() < 8000 && char_cnt >= 3 && !clean.starts_with("http") {
                        sampled_texts.push(clean.chars().take(80).collect());
                    }
                    // 每月按信息量打分保留最多 8 条高信号真实对话，供 DeepSeek 深度洞察全年脉络
                    if (14..=160).contains(&char_cnt)
                        && !clean.starts_with("http")
                        && !clean.contains("撤回了一条消息")
                        && !clean.contains("拍了拍")
                    {
                        let mut score = char_cnt.min(60);
                        if is_night {
                            score += 20;
                        }
                        if m.is_self {
                            score += 12;
                        }
                        if clean.contains('？') || clean.contains('！') || clean.contains('，') {
                            score += 10;
                        }
                        let role = if m.is_self {
                            format!("我→{}", trunc(&sess.display_name, 6))
                        } else {
                            trunc(&rank_key, 8)
                        };
                        let snippet = format!(
                            "[{} | {}] {}",
                            dt.format("%m-%d %H:%M"),
                            role,
                            trunc(&clean.replace('\n', " "), 72)
                        );
                        let bucket = &mut monthly_samples[mi];
                        if bucket.len() < bucket_cap {
                            bucket.push((score, snippet));
                        } else if let Some((min_i, &(min_s, _))) =
                            bucket.iter().enumerate().min_by_key(|(_, (s, _))| *s)
                        {
                            if score > min_s {
                                bucket[min_i] = (score, snippet);
                            }
                        }
                    }
                }
            }

            match m.parsed {
                ParsedMessageBody::Text { ref text } => {
                    report.type_counts[0] += 1;
                    if let Some(ref mut d) = duo_acc {
                        if text.contains("早安") || text.contains("早上好") {
                            d.good_morning_cnt += 1;
                        }
                        if text.contains("晚安") || text.contains("好梦") {
                            d.good_night_cnt += 1;
                        }
                    }
                }
                ParsedMessageBody::Image { .. } => report.type_counts[1] += 1,
                ParsedMessageBody::Sticker { .. } => {
                    report.type_counts[2] += 1;
                    if let Some(ref mut d) = duo_acc {
                        if m.is_self { d.my_stickers += 1; } else { d.peer_stickers += 1; }
                    }
                }
                ParsedMessageBody::Voice { .. } => report.type_counts[3] += 1,
                ParsedMessageBody::Video { .. } => report.type_counts[4] += 1,
                _ => report.type_counts[5] += 1,
            }
            if let Some(ref mut d) = duo_acc {
                match prev_ts {
                    None => {
                        if m.is_self { d.my_initiations += 1; } else { d.peer_initiations += 1; }
                    }
                    Some(pts) => {
                        let gap = (m.create_time - pts).max(0);
                        if gap >= 6 * 3600 {
                            if m.is_self { d.my_initiations += 1; } else { d.peer_initiations += 1; }
                        } else if prev_is_self != Some(m.is_self) && gap <= 7200 {
                            if m.is_self {
                                my_reply_sum += gap as f64;
                                my_reply_n += 1;
                            } else {
                                peer_reply_sum += gap as f64;
                                peer_reply_n += 1;
                            }
                        }
                    }
                }
                prev_ts = Some(m.create_time);
                prev_is_self = Some(m.is_self);
            }
        }
    }

    report.active_days = day_counts.len();
    // 计算全年最长连续聊天天数（Streak）
    let mut ordinals: Vec<u32> = day_counts
        .keys()
        .filter_map(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        .map(|d| d.ordinal())
        .collect();
    ordinals.sort_unstable();
    ordinals.dedup();
    let (mut cur_s, mut max_s, mut prev_o) = (0usize, 0usize, 0u32);
    for o in ordinals {
        if prev_o > 0 && o == prev_o + 1 {
            cur_s += 1;
        } else {
            cur_s = 1;
        }
        max_s = max_s.max(cur_s);
        prev_o = o;
    }
    report.max_streak_days = max_s;

    let sent_ratio = report.sent_messages as f32 / report.total_messages.max(1) as f32;
    report.reciprocity_label = if (0.38..=0.62).contains(&sent_ratio) {
        "双向奔赴 · 有来有往".into()
    } else if sent_ratio > 0.62 {
        "热忱发起者 · 主动分享".into()
    } else {
        "温暖倾听者 · 备受信任".into()
    };

    if let Some(mut d) = duo_acc {
        if my_reply_n > 0 {
            d.my_avg_reply_secs = (my_reply_sum / my_reply_n as f64) as f32;
        }
        if peer_reply_n > 0 {
            d.peer_avg_reply_secs = (peer_reply_sum / peer_reply_n as f64) as f32;
        }
        let balance = 1.0 - (sent_ratio - 0.5).abs() * 2.0; // 0..1
        let avg_reply = ((d.my_avg_reply_secs + d.peer_avg_reply_secs) * 0.5).max(1.0);
        let speed_score = (1.0 - (avg_reply / 1800.0).min(1.0)) * 28.0;
        let streak_score = (report.max_streak_days.min(30) as f32 / 30.0) * 28.0;
        let vol_score = ((report.total_messages as f32).ln_1p() / 10.0).min(1.0) * 24.0;
        d.affinity_score = (balance * 20.0 + speed_score + streak_score + vol_score)
            .round()
            .clamp(40.0, 99.0) as u32;
        report.duo = Some(d);
    }

    report.busiest_day = day_counts
        .into_iter()
        .max_by_key(|(_, c)| *c);

    let mut ranked: Vec<(String, usize, usize, usize)> = rank_map
        .into_iter()
        .map(|(k, (t, s, r))| (k, t, s, r))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1));
    ranked.truncate(10);
    report.top_rank = ranked;

    on_progress("正在提炼年度高频热词与人设…".into());
    let refs: Vec<&str> = sampled_texts.iter().map(String::as_str).collect();
    report.top_keywords = extract_top_keywords(&refs, 18);

    // 汇总纯「我本人」发言画像
    if report.self_portrait.self_text_msgs > 0 {
        report.self_portrait.avg_chars_per_msg =
            report.self_portrait.self_total_chars as f32 / report.self_portrait.self_text_msgs as f32;
    }
    let self_refs: Vec<&str> = self_sampled_texts.iter().map(String::as_str).collect();
    report.self_portrait.self_keywords = extract_top_keywords(&self_refs, 16);
    let mut pstyles: Vec<(String, usize, f32)> = self_peer_chars
        .into_iter()
        .filter(|(_, (c, _))| *c >= 3)
        .map(|(n, (c, ch))| (n, c, ch as f32 / c.max(1) as f32))
        .collect();
    pstyles.sort_by(|a, b| b.1.cmp(&a.1));
    pstyles.truncate(8);
    report.self_portrait.peer_styles = pstyles;
    for mut bucket in self_monthly_samples {
        bucket.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, s) in bucket {
            report.self_portrait.self_samples.push(s);
        }
    }

    let (ptitle, pdesc) = compute_persona(&report);
    report.persona_title = ptitle;
    report.persona_desc = pdesc;
    for mut bucket in monthly_samples {
        bucket.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, s) in bucket {
            report.ai_samples.push(s);
        }
    }

    Ok(report)
}

fn compute_persona(r: &AnnualReport) -> (String, String) {
    if r.total_messages == 0 {
        return (
            "静谧观察者".into(),
            "这一年留白很多，或许更多故事发生在线下相见里。".into(),
        );
    }
    let night_ratio = r.night_owl_count as f32 / r.total_messages.max(1) as f32;
    let sticker_ratio = r.type_counts[2] as f32 / r.total_messages.max(1) as f32;
    let morning_cnt: usize = r.hourly_counts[6..10].iter().sum();
    let morning_ratio = morning_cnt as f32 / r.total_messages.max(1) as f32;

    if night_ratio >= 0.16 {
        (
            "深夜灵魂捕手".into(),
            format!("23 点后留下了 {} 条消息，夜色越深，思绪越亮。", r.night_owl_count),
        )
    } else if sticker_ratio >= 0.18 {
        (
            "表情包哲学家".into(),
            format!("全年甩出 {} 张表情包，能用图表达的绝不多打字。", r.type_counts[2]),
        )
    } else if morning_ratio >= 0.20 {
        (
            "清晨元气派".into(),
            "6 点到 10 点灵感最旺，总是早早开启一天的联络。".into(),
        )
    } else if r.total_messages >= 20_000 {
        (
            "高能社交枢纽".into(),
            format!("全年 {} 条消息穿梭指尖，每一天都热气腾腾。", r.total_messages),
        )
    } else {
        (
            "温暖时光记录者".into(),
            format!("在 {} 个活跃日子里，用 {} 字写下这一年的注脚。", r.active_days, r.total_chars),
        )
    }
}

/// 纯 Rust 渲染高颜值年度总结长图海报（支持 3 款开源社区爆款风格）
pub fn render_annual_poster(report: &AnnualReport, theme: AnnualTheme) -> Result<RenderedPoster> {
    let w = 760u32;
    let (bg, card_bg, card_stroke, hero_g1, hero_g2, title_c, text_c, muted_c, accent_c, accent_soft) =
        match theme {
            AnnualTheme::MidnightStar => (
                "#0B1120", "#111B2E", "#1E293B", "#1E3A8A", "#0F172A",
                "#F8FAFC", "#E2E8F0", "#94A3B8", "#F59E0B", "#261E14",
            ),
            AnnualTheme::PaperReceipt => (
                "#F5EFE6", "#FFFDF9", "#E6DCCB", "#2C241E", "#4A3B31",
                "#29211B", "#3B312A", "#857566", "#B45309", "#FEF3C7",
            ),
            AnnualTheme::EmeraldFresh => (
                "#F1F5F9", "#FFFFFF", "#E2E8F0", "#064E3B", "#047857",
                "#0F172A", "#1E293B", "#64748B", "#059669", "#ECFDF5",
            ),
        };

    let mut y = 308u32;
    let mut blocks = String::new();

    // 1) 趋势柱状图：本周模式显示周一~周日 7 天，其余显示 1~12 月
    if report.period == ReportPeriod::ThisWeek {
        let days = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
        let max_d = report.weekday_counts.iter().copied().max().unwrap_or(1).max(1);
        let mut w_bars = String::new();
        for (i, &cnt) in report.weekday_counts.iter().enumerate() {
            let bx = 76 + (i as u32) * 90;
            let bh = ((cnt as f32 / max_d as f32) * 105.0).round().max(4.0) as u32;
            let by = y + 162 - bh;
            w_bars.push_str(&format!(
                r#"<rect x="{bx}" y="{by}" width="44" height="{bh}" rx="8" fill="{accent_c}" fill-opacity="0.90"/>
                <text x="{}" y="{}" text-anchor="middle" font-size="11.5" fill="{muted_c}">{}</text>
                <text x="{}" y="{}" text-anchor="middle" font-size="11" fill="{text_c}">{cnt}</text>"#,
                bx + 22,
                y + 182,
                days[i],
                bx + 22,
                by.saturating_sub(6)
            ));
        }
        blocks.push_str(&format!(
            r#"<rect x="28" y="{y}" width="704" height="200" rx="18" fill="{card_bg}" stroke="{card_stroke}"/>
            <text x="54" y="{}" font-size="17" fill="{title_c}" font-weight="bold">本周 7 天聊天节奏</text>
            {w_bars}"#,
            y + 34
        ));
    } else {
        let max_m = report.monthly_counts.iter().copied().max().unwrap_or(1).max(1);
        let mut m_bars = String::new();
        for (i, &cnt) in report.monthly_counts.iter().enumerate() {
            let bx = 56 + (i as u32) * 54;
            let bh = ((cnt as f32 / max_m as f32) * 105.0).round().max(4.0) as u32;
            let by = y + 162 - bh;
            m_bars.push_str(&format!(
                r#"<rect x="{bx}" y="{by}" width="28" height="{bh}" rx="6" fill="{accent_c}" fill-opacity="0.88"/>
                <text x="{}" y="{}" text-anchor="middle" font-size="11" fill="{muted_c}">{}月</text>"#,
                bx + 14,
                y + 182,
                i + 1
            ));
        }
        blocks.push_str(&format!(
            r#"<rect x="28" y="{y}" width="704" height="200" rx="18" fill="{card_bg}" stroke="{card_stroke}"/>
            <text x="54" y="{}" font-size="17" fill="{title_c}" font-weight="bold">全年 12 个月聊天节奏</text>
            {m_bars}"#,
            y + 34
        ));
    }
    y += 216;

    // 2) 24 小时作息分布
    let max_h = report.hourly_counts.iter().copied().max().unwrap_or(1).max(1);
    let mut h_bars = String::new();
    for (h, &cnt) in report.hourly_counts.iter().enumerate() {
        let bx = 52 + (h as u32) * 27;
        let bh = ((cnt as f32 / max_h as f32) * 78.0).round().max(3.0) as u32;
        let by = y + 134 - bh;
        let col = if h >= 23 || h < 5 { "#818CF8" } else { accent_c };
        h_bars.push_str(&format!(
            r#"<rect x="{bx}" y="{by}" width="18" height="{bh}" rx="4" fill="{col}" fill-opacity="0.85"/>"#
        ));
        if h % 4 == 0 {
            h_bars.push_str(&format!(
                r#"<text x="{}" y="{}" text-anchor="middle" font-size="11" fill="{muted_c}">{h:02}时</text>"#,
                bx + 9,
                y + 154
            ));
        }
    }
    blocks.push_str(&format!(
        r#"<rect x="28" y="{y}" width="704" height="172" rx="18" fill="{card_bg}" stroke="{card_stroke}"/>
        <text x="54" y="{}" font-size="17" fill="{title_c}" font-weight="bold">24 小时作息分布（深夜 {} 条）</text>
        {h_bars}"#,
        y + 34,
        report.night_owl_count
    ));
    y += 188;

    // 2.5) 双人关系档案卡片（单好友模式专属）
    if let Some(d) = &report.duo {
        let (my_w, peer_w) = if d.my_initiations == 0 && d.peer_initiations == 0 {
            (220u32, 220u32)
        } else {
            let total_init = (d.my_initiations + d.peer_initiations).max(1) as f32;
            let mw = ((d.my_initiations as f32 / total_init) * 440.0).round().max(12.0) as u32;
            (mw, 440u32.saturating_sub(mw).max(12))
        };
        blocks.push_str(&format!(
            r##"<rect x="28" y="{y}" width="704" height="168" rx="18" fill="{card_bg}" stroke="{card_stroke}"/>
            <text x="54" y="{}" font-size="17" fill="{title_c}" font-weight="bold">双人关系档案 · 默契度 {} 分</text>
            <text x="54" y="{}" font-size="13" fill="{muted_c}">主动破冰：我 {} 次  vs  对方 {} 次</text>
            <rect x="54" y="{}" width="{my_w}" height="12" rx="6" fill="{accent_c}"/>
            <rect x="{}" y="{}" width="{peer_w}" height="12" rx="6" fill="#818CF8"/>
            <text x="54" y="{}" font-size="13.5" fill="{text_c}">平均回复速度：我 {}  ·  对方 {}</text>
            <text x="54" y="{}" font-size="13.5" fill="{text_c}">表情包 PK：我 {} 张 vs 对方 {} 张  ·  早安 {} / 晚安 {}</text>"##,
            y + 34,
            d.affinity_score,
            y + 64,
            d.my_initiations,
            d.peer_initiations,
            y + 74,
            54 + my_w,
            y + 74,
            y + 114,
            fmt_reply_secs(d.my_avg_reply_secs),
            fmt_reply_secs(d.peer_avg_reply_secs),
            y + 144,
            d.my_stickers,
            d.peer_stickers,
            d.good_morning_cnt,
            d.good_night_cnt
        ));
        y += 184;
    }

    // 3) 年度 Top 5 排行榜
    if !report.top_rank.is_empty() {
        let top5 = &report.top_rank[..report.top_rank.len().min(5)];
        let rh = 66 + (top5.len() as u32) * 40;
        let max_r = top5.first().map(|x| x.1).unwrap_or(1).max(1);
        let mut r_svg = String::new();
        for (i, (name, cnt, _, _)) in top5.iter().enumerate() {
            let ry = y + 54 + (i as u32) * 40;
            let bw = ((*cnt as f32 / max_r as f32) * 320.0).round().max(16.0) as u32;
            r_svg.push_str(&format!(
                r#"<text x="54" y="{}" font-size="14" fill="{text_c}" font-weight="bold">{}. {}</text>
                <rect x="240" y="{ry}" width="320" height="14" rx="7" fill="{card_stroke}"/>
                <rect x="240" y="{ry}" width="{bw}" height="14" rx="7" fill="{accent_c}"/>
                <text x="576" y="{}" font-size="13.5" fill="{accent_c}" font-weight="bold">{cnt} 条</text>"#,
                ry + 12,
                i + 1,
                esc_xml(&trunc(name, 10)),
                ry + 12
            ));
        }
        let rtitle = match (report.period, report.is_global) {
            (ReportPeriod::ThisWeek, true) => "本周最常联系 Top 5",
            (ReportPeriod::ThisWeek, false) => "本周活跃发言 Top 5",
            (ReportPeriod::ThisMonth, true) => "本月最常联系 Top 5",
            (ReportPeriod::ThisMonth, false) => "本月活跃发言 Top 5",
            (_, true) => "年度最常联系 Top 5",
            (_, false) => "年度活跃发言 Top 5",
        };
        blocks.push_str(&format!(
            r#"<rect x="28" y="{y}" width="704" height="{rh}" rx="18" fill="{card_bg}" stroke="{card_stroke}"/>
            <text x="54" y="{}" font-size="17" fill="{title_c}" font-weight="bold">{rtitle}</text>{r_svg}"#,
            y + 34
        ));
        y += rh + 16;
    }

    // 4) 年度高频热词标签
    if !report.top_keywords.is_empty() {
        let mut pills = String::new();
        let mut px = 54u32;
        let mut py = y + 52;
        for (word, cnt) in report.top_keywords.iter().take(12) {
            let label = format!("{word} · {cnt}");
            let pw = (label.chars().count() as u32) * 13 + 26;
            if px + pw > 704 {
                px = 54;
                py += 36;
            }
            pills.push_str(&format!(
                r#"<rect x="{px}" y="{py}" width="{pw}" height="28" rx="14" fill="{accent_soft}"/>
                <text x="{}" y="{}" text-anchor="middle" font-size="13" fill="{accent_c}" font-weight="bold">{}</text>"#,
                px + pw / 2,
                py + 19,
                esc_xml(&label)
            ));
            px += pw + 10;
        }
        let kh = (py - y) + 46;
        blocks.push_str(&format!(
            r#"<rect x="28" y="{y}" width="704" height="{kh}" rx="18" fill="{card_bg}" stroke="{card_stroke}"/>
            <text x="54" y="{}" font-size="17" fill="{title_c}" font-weight="bold">年度高频热词</text>{pills}"#,
            y + 34
        ));
        y += kh + 16;
    }

    // 5) 时光印记（最忙一天 / 深夜最晚一条 / AI 寄语）
    let mut mem_lines: Vec<String> = Vec::new();
    if let Some((day, c)) = &report.busiest_day {
        mem_lines.push(format!("最热闹的一天：{day}，共聊了 {c} 条消息"));
    }
    if report.max_streak_days >= 2 {
        mem_lines.push(format!(
            "全年最长连续不断联 {} 天 · 互动节奏：{}",
            report.max_streak_days, report.reciprocity_label
        ));
    }
    if let Some((t, who, txt)) = &report.first_msg {
        mem_lines.push(format!("新年第一句话（{t} · {}）：{}", trunc(who, 8), txt));
    }
    if let Some((t, who, txt)) = &report.latest_night_msg {
        mem_lines.push(format!("最晚的深夜记忆（{t} · {}）：{}", trunc(who, 8), txt));
    }
    if !report.ai_commentary.trim().is_empty() {
        for part in wrap_text(&report.ai_commentary, 38) {
            mem_lines.push(part);
        }
    }
    if !mem_lines.is_empty() {
        let wrapped: Vec<String> = mem_lines
            .iter()
            .flat_map(|s| wrap_text(s, 40))
            .collect();
        let mh = 64 + (wrapped.len() as u32) * 28;
        let mut msvg = String::new();
        for (i, line) in wrapped.iter().enumerate() {
            msvg.push_str(&format!(
                r#"<text x="54" y="{}" font-size="14" fill="{text_c}">{}</text>"#,
                y + 62 + (i as u32) * 28,
                esc_xml(line)
            ));
        }
        blocks.push_str(&format!(
            r#"<rect x="28" y="{y}" width="704" height="{mh}" rx="18" fill="{card_bg}" stroke="{card_stroke}"/>
            <text x="54" y="{}" font-size="17" fill="{title_c}" font-weight="bold">年度时光印记</text>{msvg}"#,
            y + 34
        ));
        y += mh + 16;
    }

    let total_h = y + 40;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{total_h}" viewBox="0 0 {w} {total_h}" font-family="Microsoft YaHei, SimHei, sans-serif">
  <defs>
    <linearGradient id="annualHero" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="{hero_g1}"/><stop offset="100%" stop-color="{hero_g2}"/>
    </linearGradient>
  </defs>
  <rect width="{w}" height="{total_h}" fill="{bg}"/>
  <rect x="28" y="24" width="704" height="176" rx="22" fill="url(#annualHero)"/>
  <text x="56" y="64" font-size="14" fill="#FDE68A" font-weight="bold">TRACEMEMO · {} 记忆档案</text>
  <text x="56" y="112" font-size="26" fill="#FFFFFF" font-weight="bold">{}</text>
  <text x="56" y="150" font-size="16" fill="#E2E8F0">时光称号：「{}」 · {}</text>
  <text x="56" y="178" font-size="12.5" fill="#CBD5E1">纯 Rust 本地离线生成 · 隐私零上传</text>
  <rect x="28" y="214" width="166" height="78" rx="14" fill="{card_bg}" stroke="{card_stroke}"/>
  <text x="46" y="240" font-size="12" fill="{muted_c}">总消息数</text>
  <text x="46" y="272" font-size="23" fill="{title_c}" font-weight="bold">{}</text>
  <rect x="207" y="214" width="166" height="78" rx="14" fill="{card_bg}" stroke="{card_stroke}"/>
  <text x="225" y="240" font-size="12" fill="{muted_c}">累计总字数</text>
  <text x="225" y="272" font-size="23" fill="{accent_c}" font-weight="bold">{}</text>
  <rect x="386" y="214" width="166" height="78" rx="14" fill="{card_bg}" stroke="{card_stroke}"/>
  <text x="404" y="240" font-size="12" fill="{muted_c}">活跃天数</text>
  <text x="404" y="272" font-size="23" fill="{title_c}" font-weight="bold">{} 天</text>
  <rect x="565" y="214" width="167" height="78" rx="14" fill="{card_bg}" stroke="{card_stroke}"/>
  <text x="583" y="240" font-size="12" fill="{muted_c}">发出 / 收到</text>
  <text x="583" y="272" font-size="18" fill="{accent_c}" font-weight="bold">{} / {}</text>
  {blocks}
  <text x="380" y="{}" text-anchor="middle" font-size="12" fill="{muted_c}">迹忆 TraceMemo-RS · 轻量纯 Rust 本地版</text>
</svg>"##,
        esc_xml(&report.period_label),
        esc_xml(&trunc(&report.scope_title, 26)),
        esc_xml(&report.persona_title),
        esc_xml(&trunc(&report.persona_desc, 26)),
        report.total_messages,
        format_wan(report.total_chars),
        report.active_days,
        report.sent_messages,
        report.received_messages,
        total_h - 14
    );

    render_svg_to_poster(&svg, w, total_h)
}

/// 导出单文件离线交互 HTML 年终报告（无任何外部 CDN 依赖，双击即看）
pub fn export_annual_html(report: &AnnualReport, out_path: &Path) -> Result<()> {
    let max_m = report.monthly_counts.iter().copied().max().unwrap_or(1).max(1);
    let m_bars: String = report
        .monthly_counts
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let pct = (c as f32 / max_m as f32 * 100.0).max(3.0);
            format!(
                "<div class='bar-col'><div class='bar' style='height:{pct:.1}%' title='{}月: {c}条'></div><span>{}月</span></div>",
                i + 1,
                i + 1
            )
        })
        .collect();

    let rank_rows: String = report
        .top_rank
        .iter()
        .enumerate()
        .map(|(i, (n, c, s, r))| {
            format!(
                "<tr><td>#{}</td><td>{}</td><td><b>{c}</b></td><td>{s} / {r}</td></tr>",
                i + 1,
                esc_xml(n)
            )
        })
        .collect();

    let kws_html: String = report
        .top_keywords
        .iter()
        .map(|(w, c)| format!("<span class='tag'>{} <em>{c}</em></span>", esc_xml(w)))
        .collect();

    let duo_block = if let Some(d) = &report.duo {
        format!(
            "<section class='card'><h2>双人关系档案 · 默契度 {} 分</h2><p>主动破冰：我 <b>{}</b> 次 vs 对方 <b>{}</b> 次<br/>平均回复速度：我 <b>{}</b> · 对方 <b>{}</b><br/>表情包 PK：我 <b>{}</b> 张 vs 对方 <b>{}</b> 张 · 早安 <b>{}</b> 次 / 晚安 <b>{}</b> 次</p></section>",
            d.affinity_score,
            d.my_initiations,
            d.peer_initiations,
            fmt_reply_secs(d.my_avg_reply_secs),
            fmt_reply_secs(d.peer_avg_reply_secs),
            d.my_stickers,
            d.peer_stickers,
            d.good_morning_cnt,
            d.good_night_cnt
        )
    } else {
        String::new()
    };

    let ai_block = if report.ai_commentary.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<section class='card'><h2>AI 年度寄语</h2><p class='ai-txt'>{}</p></section>",
            esc_xml(&report.ai_commentary).replace('\n', "<br/>")
        )
    };
    let self_block = if report.self_ai_analysis.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<section class='card'><h2>深度自我剖析 · 照见自己</h2><p class='ai-txt'>{}</p></section>",
            esc_xml(&report.self_ai_analysis).replace('\n', "<br/>")
        )
    };

    let html = format!(
        r#"<!DOCTYPE html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{year} 微信年终总结 · {title}</title>
<style>
body{{margin:0;background:#0b1120;color:#e2e8f0;font-family:"Microsoft YaHei",system-ui,sans-serif;line-height:1.6}}
.wrap{{max-width:780px;margin:0 auto;padding:28px 18px 60px}}
.hero{{background:linear-gradient(135deg,#1e3a8a,#065f46);border-radius:20px;padding:30px;margin-bottom:18px}}
.hero h1{{margin:8px 0;font-size:28px;color:#fff}}.badge{{color:#fde68a;font-weight:700;font-size:13px}}
.grid{{display:grid;grid-template-columns:repeat(4,1fr);gap:12px;margin-bottom:18px}}
.kpi{{background:#111b2e;border:1px solid #1e293b;border-radius:14px;padding:16px}}
.kpi small{{color:#94a3b8;display:block}}.kpi b{{font-size:22px;color:#f8fafc}}
.card{{background:#111b2e;border:1px solid #1e293b;border-radius:16px;padding:20px;margin-bottom:16px}}
.card h2{{margin:0 0 14px;font-size:17px;color:#f8fafc}}
.bars{{display:flex;align-items:flex-end;gap:8px;height:140px;padding-top:12px}}
.bar-col{{flex:1;display:flex;flex-direction:column;align-items:center;height:100%;justify-content:flex-end}}
.bar{{width:100%;background:linear-gradient(180deg,#f59e0b,#10b981);border-radius:6px 6px 2px 2px}}
.bar-col span{{font-size:11px;color:#94a3b8;margin-top:6px}}
table{{width:100%;border-collapse:collapse}}td,th{{padding:8px;border-bottom:1px solid #1e293b;text-align:left;font-size:14px}}
.tag{{display:inline-block;background:#1e293b;color:#fde68a;padding:5px 12px;border-radius:99px;margin:4px;font-size:13px}}
.tag em{{font-style:normal;color:#94a3b8;margin-left:4px}}.ai-txt{{color:#f1f5f9;font-size:15px}}
</style></head><body><div class="wrap">
<div class="hero"><div class="badge">TRACEMEMO · {year} 年度记忆档案</div><h1>{title}</h1>
<div>年度称号：<b>「{persona}」</b> — {pdesc}</div></div>
<div class="grid">
  <div class="kpi"><small>全年总消息</small><b>{total}</b></div>
  <div class="kpi"><small>累计总字数</small><b>{chars}</b></div>
  <div class="kpi"><small>活跃天数</small><b>{days} 天</b></div>
  <div class="kpi"><small>深夜消息</small><b>{night} 条</b></div>
</div>
<section class="card"><h2>全年 12 个月活跃走势</h2><div class="bars">{m_bars}</div></section>
{duo_block}
<section class="card"><h2>年度高频热词</h2><div>{kws_html}</div></section>
<section class="card"><h2>年度排行榜</h2><table><tr><th>排名</th><th>对象</th><th>总消息</th><th>发出 / 收到</th></tr>{rank_rows}</table></section>
{ai_block}
{self_block}
</div></body></html>"#,
        year = report.year,
        title = esc_xml(&report.scope_title),
        persona = esc_xml(&report.persona_title),
        pdesc = esc_xml(&report.persona_desc),
        total = report.total_messages,
        chars = format_wan(report.total_chars),
        days = report.active_days,
        night = report.night_owl_count,
    );
    fs::write(out_path, html)?;
    Ok(())
}

pub fn fmt_reply_secs(secs: f32) -> String {
    if secs <= 0.5 {
        "-".into()
    } else if secs < 60.0 {
        format!("{:.0} 秒秒回", secs)
    } else {
        format!("{:.1} 分钟", secs / 60.0)
    }
}

fn format_wan(n: usize) -> String {
    if n >= 10_000 {
        format!("{:.1}万", n as f64 / 10_000.0)
    } else {
        n.to_string()
    }
}

fn trunc(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn esc_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn wrap_text(s: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch == '\n' {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            continue;
        }
        cur.push(ch);
        if cur.chars().count() >= max_chars {
            lines.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_annual_poster_and_html_render() {
        let mut r = AnnualReport {
            year: 2026,
            scope_title: "2026 个人微信年度报告".into(),
            is_global: true,
            scanned_sessions: 30,
            total_messages: 18520,
            sent_messages: 8420,
            received_messages: 10100,
            total_chars: 245_800,
            active_days: 342,
            night_owl_count: 1420,
            busiest_day: Some(("2026-10-01".into(), 512)),
            top_rank: vec![("家人群".into(), 4200, 1800, 2400)],
            top_keywords: vec![("周末".into(), 120), ("旅行".into(), 88)],
            persona_title: "温暖时光记录者".into(),
            persona_desc: "在 342 个活跃日子里写下注脚".into(),
            ..Default::default()
        };
        r.monthly_counts = [1200, 1500, 1100, 1400, 1800, 1600, 1900, 2100, 1500, 1700, 1400, 1320];
        r.hourly_counts[22] = 900;
        let poster = render_annual_poster(&r, AnnualTheme::PaperReceipt).unwrap();
        assert!(poster.width == 760 && poster.height > 600 && !poster.png_bytes.is_empty());
        let tmp = std::env::temp_dir().join("tracememo_annual_test.html");
        export_annual_html(&r, &tmp).unwrap();
        let html = fs::read_to_string(&tmp).unwrap();
        assert!(html.contains("2026 个人微信年度报告"));
        let _ = fs::remove_file(tmp);
    }
}
