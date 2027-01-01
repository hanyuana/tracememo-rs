use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Local, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use tracememo_core::{ChatMessage, ParsedMessageBody};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SummaryTimeScope {
    Today,
    Last24Hours,
    Last3Days,
    Last7Days,
    RecentCount,
}

impl SummaryTimeScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "今日 (00:00 至今)",
            Self::Last24Hours => "近 24 小时",
            Self::Last3Days => "近 3 天",
            Self::Last7Days => "近 7 天",
            Self::RecentCount => "按采样条数上限",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GroupIntelDossier {
    pub scope_label: String,
    pub used_fallback_recent: bool,
    pub total_messages: usize,
    pub active_speakers: usize,
    pub total_images: usize,
    pub total_videos: usize,
    pub total_stickers: usize,
    /// (昵称, 发言数, 图片数)
    pub top_speakers: Vec<(String, usize, usize)>,
    /// (高频热词, 出现次数)
    pub top_keywords: Vec<(String, usize)>,
    /// (昵称, 趣味称号, 评语) — 参考原版迹忆「群友图鉴」
    pub member_titles: Vec<(String, String, String)>,
    /// (昵称, 时间, 代表金句)
    pub highlight_quotes: Vec<(String, String, String)>,
}

impl GroupIntelDossier {
    pub fn headline_badge(&self) -> String {
        if self.total_messages == 0 {
            return format!("{} · 暂无消息", self.scope_label);
        }
        format!(
            "{} · {} 条消息 · {} 位活跃 · {} 张图",
            self.scope_label, self.total_messages, self.active_speakers, self.total_images
        )
    }

    pub fn format_for_llm(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "【统计档案（{}）】\n- 有效消息：{} 条\n- 活跃成员：{} 人\n- 图片：{} 张，视频：{} 个，表情包：{} 个\n",
            self.scope_label,
            self.total_messages,
            self.active_speakers,
            self.total_images,
            self.total_videos,
            self.total_stickers
        ));
        if !self.top_speakers.is_empty() {
            out.push_str("\n【发言活跃榜】\n");
            for (i, (name, cnt, imgs)) in self.top_speakers.iter().take(8).enumerate() {
                out.push_str(&format!("{}. {}：{} 条消息（含 {} 张图）\n", i + 1, name, cnt, imgs));
            }
        }
        if !self.member_titles.is_empty() {
            out.push_str("\n【群友趣味称号】\n");
            for (name, title, reason) in &self.member_titles {
                out.push_str(&format!("- {}「{}」：{}\n", name, title, reason));
            }
        }
        if !self.top_keywords.is_empty() {
            let kws: Vec<String> = self
                .top_keywords
                .iter()
                .take(12)
                .map(|(w, c)| format!("{w}({c})"))
                .collect();
            out.push_str(&format!("\n【高频热词】{}\n", kws.join("、")));
        }
        if !self.highlight_quotes.is_empty() {
            out.push_str("\n【代表性原话摘录】\n");
            for (sender, t, text) in self.highlight_quotes.iter().take(10) {
                out.push_str(&format!("- [{t}] {sender}: {text}\n"));
            }
        }
        out
    }
}

pub fn filter_messages_by_scope(
    all_msgs: &[ChatMessage],
    scope: SummaryTimeScope,
    max_count: usize,
) -> (Vec<ChatMessage>, String, bool) {
    if all_msgs.is_empty() {
        return (Vec::new(), scope.label().to_string(), false);
    }
    let now = Local::now();
    let cutoff_ts: Option<i64> = match scope {
        SummaryTimeScope::Today => Local
            .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
            .single()
            .map(|dt| dt.timestamp()),
        SummaryTimeScope::Last24Hours => Some(now.timestamp() - 86_400),
        SummaryTimeScope::Last3Days => Some(now.timestamp() - 86_400 * 3),
        SummaryTimeScope::Last7Days => Some(now.timestamp() - 86_400 * 7),
        SummaryTimeScope::RecentCount => None,
    };

    if let Some(cut) = cutoff_ts {
        let matched: Vec<ChatMessage> = all_msgs
            .iter()
            .filter(|m| m.create_time >= cut)
            .cloned()
            .collect();
        if !matched.is_empty() {
            let len = matched.len();
            let tail = if len > max_count {
                matched[len - max_count..].to_vec()
            } else {
                matched
            };
            return (tail, scope.label().to_string(), false);
        }
        let fallback_n = max_count.min(300).min(all_msgs.len());
        let tail = all_msgs[all_msgs.len() - fallback_n..].to_vec();
        return (
            tail,
            format!("{}暂无新消息，已取最近 {} 条", scope.label(), fallback_n),
            true,
        );
    }

    let take_n = max_count.min(all_msgs.len());
    (
        all_msgs[all_msgs.len() - take_n..].to_vec(),
        format!("最近 {take_n} 条记录"),
        false,
    )
}

pub fn analyze_group_intel(
    _session_name: &str,
    messages: &[ChatMessage],
    scope_label: String,
    used_fallback_recent: bool,
) -> GroupIntelDossier {
    let mut spk_msgs: HashMap<String, usize> = HashMap::new();
    let mut spk_imgs: HashMap<String, usize> = HashMap::new();
    let mut spk_stickers: HashMap<String, usize> = HashMap::new();
    let mut spk_night: HashMap<String, usize> = HashMap::new();
    let mut total_valid = 0usize;
    let mut total_images = 0usize;
    let mut total_videos = 0usize;
    let mut total_stickers = 0usize;
    let mut text_samples: Vec<&str> = Vec::new();
    let mut quotes: Vec<(usize, String, String, String)> = Vec::new();

    for m in messages {
        if m.message_type == 10000 || m.message_type == 10002 {
            continue;
        }
        total_valid += 1;
        let sender = if m.sender_name.trim().is_empty() {
            if m.is_self { "我".to_string() } else { "群成员".to_string() }
        } else {
            m.sender_name.clone()
        };
        *spk_msgs.entry(sender.clone()).or_insert(0) += 1;

        if let Some(dt) = Local.timestamp_opt(m.create_time, 0).single() {
            let h = dt.hour();
            if h >= 23 || h < 5 {
                *spk_night.entry(sender.clone()).or_insert(0) += 1;
            }
        }

        match &m.parsed {
            ParsedMessageBody::Image { .. } => {
                total_images += 1;
                *spk_imgs.entry(sender).or_insert(0) += 1;
            }
            ParsedMessageBody::Video { .. } => {
                total_videos += 1;
            }
            ParsedMessageBody::Sticker { .. } => {
                total_stickers += 1;
                *spk_stickers.entry(sender).or_insert(0) += 1;
            }
            ParsedMessageBody::Text { text } => {
                let t = text.trim();
                let chars = t.chars().count();
                if chars >= 4 && !t.starts_with("http") {
                    text_samples.push(t);
                    if (10..=90).contains(&chars) && quotes.len() < 40 {
                        let ts = Local
                            .timestamp_opt(m.create_time, 0)
                            .single()
                            .map(|d| d.format("%m-%d %H:%M").to_string())
                            .unwrap_or_default();
                        quotes.push((chars, sender, ts, t.replace('\n', " ")));
                    }
                }
            }
            _ => {}
        }
    }

    let mut top_speakers: Vec<(String, usize, usize)> = spk_msgs
        .iter()
        .map(|(k, &v)| (k.clone(), v, *spk_imgs.get(k).unwrap_or(&0)))
        .collect();
    top_speakers.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
    let active_speakers = top_speakers.len();
    top_speakers.truncate(12);

    let mut member_titles = Vec::new();
    let mut titled: HashSet<String> = HashSet::new();
    if let Some((name, cnt, _)) = top_speakers.first() {
        if *cnt >= 3 {
            member_titles.push((name.clone(), "灵魂话痨".into(), format!("贡献 {cnt} 条发言，撑起全场节奏")));
            titled.insert(name.clone());
        }
    }
    if let Some((name, cnt)) = spk_night.iter().max_by_key(|(_, &c)| c) {
        if *cnt >= 2 && titled.insert(name.clone()) {
            member_titles.push((name.clone(), "深夜守夜人".into(), format!("23:00 后活跃 {cnt} 次")));
        }
    }
    if let Some((name, cnt)) = spk_imgs.iter().max_by_key(|(_, &c)| c) {
        if *cnt >= 2 && titled.insert(name.clone()) {
            member_titles.push((name.clone(), "现场摄影师".into(), format!("分享 {cnt} 张实拍/图片")));
        }
    }
    if let Some((name, cnt)) = spk_stickers.iter().max_by_key(|(_, &c)| c) {
        if *cnt >= 2 && titled.insert(name.clone()) {
            member_titles.push((name.clone(), "表情包大户".into(), format!("斗图输出 {cnt} 张表情")));
        }
    }

    let top_keywords = extract_top_keywords(&text_samples, 20);

    quotes.sort_by(|a, b| b.0.cmp(&a.0));
    let highlight_quotes = quotes
        .into_iter()
        .take(10)
        .map(|(_, s, t, txt)| (s, t, txt))
        .collect();

    GroupIntelDossier {
        scope_label,
        used_fallback_recent,
        total_messages: total_valid,
        active_speakers,
        total_images,
        total_videos,
        total_stickers,
        top_speakers,
        top_keywords,
        member_titles,
        highlight_quotes,
    }
}

/// 纯 Rust 零依赖轻量中文/英文高频词统计（供群聊洞察与年终总结共用，无需 Python/Jieba）
pub fn extract_top_keywords(texts: &[&str], top_n: usize) -> Vec<(String, usize)> {
    const STOP_WORDS: &[&str] = &[
        "这个", "那个", "什么", "怎么", "就是", "还是", "没有", "可以", "不是", "已经",
        "现在", "今天", "明天", "昨天", "时候", "因为", "所以", "如果", "但是", "然后",
        "一下", "一点", "一个", "我们", "你们", "他们", "自己", "知道", "觉得", "感觉",
        "真的", "确实", "应该", "可能", "比较", "非常", "哈哈哈", "哈哈", "呵呵", "好的",
        "收到", "谢谢", "感谢", "请问", "大家", "各位", "老板", "这里", "那里", "这样",
        "那样", "东西", "事情", "问题", "不会", "不能", "不要", "不用", "还有", "或者",
        "而且", "不过", "只是", "其实", "应该", "肯定", "直接", "看看", "过来", "出来",
        "起来", "下去", "回去", "进去", "的话", "这么", "那么", "多少", "几个", "哪些",
        "哪里", "为什么", "有没有", "是不是", "能不能", "好吧", "行吧", "嗯嗯", "哦哦",
        "我的", "你的", "他的", "她的", "我了", "你了", "给我", "给你", "也不", "都没",
        "都是", "也是", "我也", "你也", "我就", "你就", "我要", "你要", "我在", "你在",
        "我想", "你想", "我说", "你说", "我看", "你看", "我不", "你不", "我都", "你都",
    ];
    let stop: HashSet<&str> = STOP_WORDS.iter().copied().collect();
    let mut freq: HashMap<String, usize> = HashMap::new();

    for &raw in texts {
        let mut cjk_run: Vec<char> = Vec::new();
        let mut ascii_run = String::new();
        let flush_cjk = |run: &mut Vec<char>, freq: &mut HashMap<String, usize>| {
            if run.len() >= 2 {
                let capped = run.len().min(60);
                for n in [2usize, 3usize] {
                    if capped >= n {
                        for win in run[..capped].windows(n) {
                            let w: String = win.iter().collect();
                            if !stop.contains(w.as_str()) {
                                *freq.entry(w).or_insert(0) += 1;
                            }
                        }
                    }
                }
            }
            run.clear();
        };
        let flush_ascii = |run: &mut String, freq: &mut HashMap<String, usize>| {
            if run.len() >= 3 && run.len() <= 16 && !run.chars().all(|c| c.is_ascii_digit()) {
                let low = run.to_ascii_lowercase();
                if !matches!(low.as_str(), "http" | "https" | "www" | "com" | "cn" | "the" | "and") {
                    *freq.entry(run.clone()).or_insert(0) += 1;
                }
            }
            run.clear();
        };

        for ch in raw.chars() {
            if is_cjk(ch) {
                flush_ascii(&mut ascii_run, &mut freq);
                cjk_run.push(ch);
            } else if ch.is_ascii_alphanumeric() {
                flush_cjk(&mut cjk_run, &mut freq);
                ascii_run.push(ch);
            } else {
                flush_cjk(&mut cjk_run, &mut freq);
                flush_ascii(&mut ascii_run, &mut freq);
            }
        }
        flush_cjk(&mut cjk_run, &mut freq);
        flush_ascii(&mut ascii_run, &mut freq);
    }

    let mut ranked: Vec<(String, usize)> = freq
        .into_iter()
        .filter(|(_, c)| *c >= 2)
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.len().cmp(&a.0.len())));

    // 去除被更高频长词完全覆盖的碎片短词
    let mut picked: Vec<(String, usize)> = Vec::new();
    for (word, cnt) in ranked {
        if picked.len() >= top_n {
            break;
        }
        let redundant = picked
            .iter()
            .any(|(pw, pc)| pw.contains(&word) && (*pc * 10 >= cnt * 7));
        if !redundant {
            picked.push((word, cnt));
        }
    }
    picked
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

/// 将聊天记录压缩去噪为高密度纯文本，供群聊总结大模型使用
pub fn build_compressed_transcript(messages: &[ChatMessage], max_chars: usize) -> String {
    let mut out = String::new();
    for m in messages {
        if m.message_type == 10000 || m.message_type == 10002 {
            continue;
        }
        let body = m.parsed.searchable_text();
        let trimmed = body.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ts = Local
            .timestamp_opt(m.create_time, 0)
            .single()
            .map(|d| d.format("%m-%d %H:%M").to_string())
            .unwrap_or_default();
        let sender = if m.sender_name.trim().is_empty() {
            if m.is_self { "我" } else { "群友" }
        } else {
            m.sender_name.as_str()
        };
        let line = format!("[{ts}] {sender}: {}\n", trimmed.replace('\n', " "));
        if out.chars().count() + line.chars().count() > max_chars {
            break;
        }
        out.push_str(&line);
    }
    out
}
