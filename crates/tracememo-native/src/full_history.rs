use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::Result;
use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use tracememo_core::wcdb_ffi::WcdbConnection;
use tracememo_core::{ParsedMessageBody, SessionSummary};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonthBatchDigest {
    pub key: String,
    pub month_label: String,
    pub msg_count: usize,
    pub self_count: usize,
    pub digest: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FullPmVault {
    pub digests: BTreeMap<String, MonthBatchDigest>,
    pub final_life_report: String,
    pub final_self_portrait: String,
    pub last_scanned_sessions: usize,
    pub last_scanned_merged_msgs: usize,
}

impl FullPmVault {
    pub fn load(app_data_dir: &Path) -> Self {
        fs::read_to_string(app_data_dir.join("full_pm_memory_vault.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, app_data_dir: &Path) {
        let _ = fs::create_dir_all(app_data_dir);
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(app_data_dir.join("full_pm_memory_vault.json"), json);
        }
    }

    pub fn clear_cache(&mut self, app_data_dir: &Path) {
        self.digests.clear();
        self.final_life_report.clear();
        self.final_self_portrait.clear();
        self.last_scanned_sessions = 0;
        self.last_scanned_merged_msgs = 0;
        self.save(app_data_dir);
    }

    pub fn total_cached_msgs(&self) -> usize {
        self.digests.values().map(|d| d.msg_count).sum()
    }
}

#[derive(Debug, Clone)]
pub struct PmMonthBatch {
    pub key: String,
    pub month_label: String,
    pub msg_count: usize,
    pub self_count: usize,
    pub body: String,
}

fn is_system_pm(s: &SessionSummary) -> bool {
    let u = s.username.to_lowercase();
    let n = s.display_name.to_lowercase();
    u.starts_with("gh_")
        || u.starts_with("weixin")
        || u.starts_with("filehelper")
        || u.starts_with("fmessage")
        || u.starts_with("newsapp")
        || u.starts_with("mphelper")
        || u.starts_with("qqmail")
        || u.contains("pay")
        || n.contains("微信支付")
        || n.contains("微信团队")
        || n.contains("服务通知")
        || n.contains("公众号")
        || n.contains("订阅号")
        || n.contains("文件传输助手")
}

fn is_noise_text(s: &str) -> bool {
    let t = s.trim();
    let len = t.chars().count();
    if len < 3 || t.starts_with("http://") || t.starts_with("https://") {
        return true;
    }
    if t.contains("撤回了一条消息")
        || t.contains("拍了拍")
        || t.contains("当前版本不支持展示该内容")
        || t.contains("你已添加了")
        || t.contains("以上是打招呼的内容")
    {
        return true;
    }
    matches!(
        t,
        "好的" | "好哒" | "收到" | "嗯嗯" | "嗯嗯嗯" | "哈哈" | "哈哈哈" | "哈哈哈哈"
            | "可以" | "行吧" | "没事" | "谢谢" | "谢谢啦" | "知道了" | "拜拜" | "ok" | "OK" | "111"
    )
}

fn trunc(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// 扫描全部私聊历史记录 -> 本地零成本去噪 + 同人 3 分钟连发合并 -> 按月切分成安全精读批次
pub fn collect_all_private_batches(
    conn: &WcdbConnection,
    all_sessions: &[SessionSummary],
    on_progress: impl Fn(String),
) -> Result<(usize, usize, Vec<PmMonthBatch>)> {
    let targets: Vec<&SessionSummary> = all_sessions
        .iter()
        .filter(|s| !s.is_group && !s.username.ends_with("@chatroom") && !is_system_pm(s))
        .collect();

    // month_key ("YYYY-MM") -> Vec<(ts, is_self, formatted_line)>
    let mut by_month: BTreeMap<String, Vec<(i64, bool, String)>> = BTreeMap::new();
    let mut total_merged = 0usize;
    let total_sess = targets.len();

    for (idx, sess) in targets.iter().enumerate() {
        if idx % 10 == 0 {
            on_progress(format!(
                "正在全量扫描私聊历史 ({}/{}) · {}…",
                idx + 1,
                total_sess,
                trunc(&sess.display_name, 10)
            ));
        }
        let msgs = conn
            .fetch_messages_in_time_range(&sess.username, 1, i64::MAX)
            .unwrap_or_default();
        if msgs.is_empty() {
            continue;
        }

        // 第一层：同会话内 180 秒同人连发合并（大幅压缩碎片消息，保留完整语义）
        let peer_short = trunc(&sess.display_name, 8);
        let mut cur_ts = 0i64;
        let mut cur_self = false;
        let mut cur_buf = String::new();

        let flush = |ts: i64,
                     is_self: bool,
                     buf: &mut String,
                     by_month: &mut BTreeMap<String, Vec<(i64, bool, String)>>,
                     total_merged: &mut usize| {
            let trimmed = buf.trim();
            if trimmed.chars().count() >= 4 {
                if let Some(dt) = Local.timestamp_opt(ts, 0).single() {
                    let mk = dt.format("%Y-%m").to_string();
                    let role = if is_self {
                        format!("我→{peer_short}")
                    } else {
                        peer_short.clone()
                    };
                    let line = format!(
                        "[{} | {}] {}",
                        dt.format("%m-%d %H:%M"),
                        role,
                        trunc(&trimmed.replace('\n', " "), 150)
                    );
                    by_month.entry(mk).or_default().push((ts, is_self, line));
                    *total_merged += 1;
                }
            }
            buf.clear();
        };

        for m in msgs {
            let ParsedMessageBody::Text { ref text } = m.parsed else {
                continue;
            };
            let clean = text.trim();
            if is_noise_text(clean) {
                continue;
            }
            let can_merge = !cur_buf.is_empty()
                && cur_self == m.is_self
                && (m.create_time - cur_ts).abs() <= 180
                && cur_buf.chars().count() + clean.chars().count() <= 145;
            if can_merge {
                cur_buf.push('，');
                cur_buf.push_str(clean);
            } else {
                if !cur_buf.is_empty() {
                    flush(cur_ts, cur_self, &mut cur_buf, &mut by_month, &mut total_merged);
                }
                cur_ts = m.create_time;
                cur_self = m.is_self;
                cur_buf.push_str(clean);
            }
        }
        if !cur_buf.is_empty() {
            flush(cur_ts, cur_self, &mut cur_buf, &mut by_month, &mut total_merged);
        }
    }

    // 第二层：每月按时间排序，切成 ≤ 900 条且 ≤ 55,000 字的安全精读批次
    let mut batches: Vec<PmMonthBatch> = Vec::new();
    for (mk, mut rows) in by_month {
        rows.sort_by_key(|(ts, _, _)| *ts);
        let month_label = if mk.len() == 7 {
            format!("{}年{}月", &mk[0..4], &mk[5..7])
        } else {
            mk.clone()
        };
        let mut part = 1usize;
        let mut body = String::new();
        let mut cnt = 0usize;
        let mut self_cnt = 0usize;
        let mut chars = 0usize;

        for (_, is_self, line) in rows {
            let lc = line.chars().count();
            if cnt > 0 && (cnt >= 900 || chars + lc > 55_000) {
                batches.push(PmMonthBatch {
                    key: format!("{mk}#{part}"),
                    month_label: format!("{month_label}（第{part}批）"),
                    msg_count: cnt,
                    self_count: self_cnt,
                    body: std::mem::take(&mut body),
                });
                part += 1;
                cnt = 0;
                self_cnt = 0;
                chars = 0;
            }
            body.push_str("- ");
            body.push_str(&line);
            body.push('\n');
            cnt += 1;
            if is_self {
                self_cnt += 1;
            }
            chars += lc;
        }
        if cnt > 0 {
            let label = if part == 1 {
                month_label
            } else {
                format!("{month_label}（第{part}批）")
            };
            batches.push(PmMonthBatch {
                key: format!("{mk}#{part}"),
                month_label: label,
                msg_count: cnt,
                self_count: self_cnt,
                body,
            });
        }
    }

    Ok((total_sess, total_merged, batches))
}

fn esc_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn export_full_history_html(vault: &FullPmVault, out_path: &Path) -> Result<()> {
    let mut cards = String::new();
    for d in vault.digests.values() {
        cards.push_str(&format!(
            "<section class='card'><h3>{} <small>（{} 条有效私聊，我发 {} 条）</small></h3><p>{}</p></section>",
            esc_html(&d.month_label),
            d.msg_count,
            d.self_count,
            esc_html(&d.digest).replace('\n', "<br/>")
        ));
    }
    let life_sec = if vault.final_life_report.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<section class='card hero-card'><h2>全量私聊人生编年史总评</h2><p>{}</p></section>",
            esc_html(&vault.final_life_report).replace('\n', "<br/>")
        )
    };
    let self_sec = if vault.final_self_portrait.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<section class='card hero-card'><h2>100% 全量深度自我剖析 · 照见自己</h2><p>{}</p></section>",
            esc_html(&vault.final_self_portrait).replace('\n', "<br/>")
        )
    };

    let html = format!(
        r#"<!DOCTYPE html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>迹忆 TraceMemo · 全量私聊历史深度档案</title>
<style>
body{{margin:0;background:#0b1120;color:#e2e8f0;font-family:"Microsoft YaHei",system-ui,sans-serif;line-height:1.75}}
.wrap{{max-width:860px;margin:0 auto;padding:32px 20px 64px}}
.banner{{background:linear-gradient(135deg,#1d4ed8,#4f46e5);border-radius:20px;padding:28px 32px;margin-bottom:20px}}
.banner h1{{margin:0 0 8px;color:#fff;font-size:26px}}.banner p{{margin:0;color:#dbeafe;font-size:14px}}
.card{{background:#111b2e;border:1px solid #1e293b;border-radius:16px;padding:22px;margin-bottom:16px}}
.hero-card{{border-color:#6366f1}}
h2{{margin:0 0 12px;font-size:19px;color:#f8fafc}}h3{{margin:0 0 10px;font-size:16px;color:#93c5fd}}
small{{color:#94a3b8;font-weight:normal}}p{{margin:0;color:#e2e8f0;font-size:14.5px}}
</style></head><body><div class="wrap">
<div class="banner"><h1>迹忆 TraceMemo · 全量私聊历史记忆档案</h1>
<p>已覆盖 {} 个私聊会话 · 累计精读 {} 个月度批次（{} 条高信号合并私聊）· 纯本地离线保存</p></div>
{life_sec}
{self_sec}
<h2>月度私聊精读记忆卡片（按时间轴）</h2>
{cards}
</div></body></html>"#,
        vault.last_scanned_sessions,
        vault.digests.len(),
        vault.total_cached_msgs(),
    );
    fs::write(out_path, html)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vault_roundtrip_and_noise_filter() {
        assert!(is_noise_text("好的"));
        assert!(is_noise_text("https://example.com"));
        assert!(!is_noise_text("今天突然想明白了一个道理"));

        let tmp = std::env::temp_dir().join(format!("tm_full_vault_{}", std::process::id()));
        let mut v = FullPmVault::default();
        v.digests.insert(
            "2026-12#1".into(),
            MonthBatchDigest {
                key: "2026-12#1".into(),
                month_label: "2026年12月".into(),
                msg_count: 420,
                self_count: 210,
                digest: "测试月度记忆卡片".into(),
                updated_at: 1700000000,
            },
        );
        v.save(&tmp);
        let loaded = FullPmVault::load(&tmp);
        assert_eq!(loaded.digests.len(), 1);
        assert_eq!(loaded.total_cached_msgs(), 420);
        let _ = fs::remove_dir_all(&tmp);
    }
}
