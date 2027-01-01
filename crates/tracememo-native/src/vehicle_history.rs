use std::{collections::HashSet, fmt::Write, fs, path::Path};
use anyhow::{Context, Result};
use chrono::{Local, NaiveDate, TimeZone};
use serde_json::json;
use sha2::{Digest, Sha256};
use tracememo_core::{ChatMessage, SessionSummary, wcdb_ffi::WcdbConnection, winsqlite::{exec_sqlite_rw, query_sqlite_rows, SqlVal}};

use crate::{backend::{SharedCore, select_blackboard_photos}, explainer_video::{listing_price, listing_specs, listing_title, model_without_amount, WorkDir}, group_intel::{analyze_product_history, explicit_vehicle_brand, vehicle_identity, DetectedListing}};

fn sql(text: &str) -> String { text.replace('\'', "''") }

fn read_messages(path: &Path, account: &str, session_id: &str, from: i64, to: i64) -> Result<Vec<ChatMessage>> {
    let rows = query_sqlite_rows(path, &format!(
        "SELECT payload FROM studio_messages WHERE account='{account}' AND session='{session_id}' AND          stamp>={from} AND stamp<{to} ORDER BY stamp, local_id"
    ))?;
    rows.iter().map(|row| {
        let payload = row.get("payload").and_then(SqlVal::as_str).context("归档缺少正文")?;
        Ok(serde_json::from_str(payload)?)
    }).collect()
}

fn stamp(date: NaiveDate) -> Result<i64> {
    Ok(Local.from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap()).single().context("日期无法转换")?.timestamp())
}

fn initialize(destination: &Path) -> Result<()> {
    exec_sqlite_rw(destination, "PRAGMA journal_mode=WAL;
       CREATE TABLE IF NOT EXISTS products (
         id TEXT PRIMARY KEY, post_date TEXT NOT NULL, posted_at INTEGER NOT NULL,
         title TEXT NOT NULL, brand TEXT NOT NULL, price_wan REAL, mileage_wan REAL,
         image_status TEXT NOT NULL, candidate_images INTEGER NOT NULL,
         archived_only INTEGER NOT NULL DEFAULT 1, details TEXT NOT NULL
       );
       CREATE INDEX IF NOT EXISTS idx_products_date ON products(post_date, posted_at DESC);
       CREATE TABLE IF NOT EXISTS processing_days (
         post_date TEXT PRIMARY KEY, products INTEGER NOT NULL, images_complete INTEGER NOT NULL DEFAULT 0
       );")
}

fn build_product(day: NaiveDate, listing: &DetectedListing, mileage: &regex::Regex, verified: bool) -> Option<(String, String)> {
    let text = listing.vehicle_text.as_deref()?;
    let (inferred, _) = vehicle_identity(text, &listing.brand_or_tag);
    let brand = explicit_vehicle_brand(text).unwrap_or(&inferred).to_owned();
    let body = text.trim_start();
    if brand.is_empty() || brand == "车源" || ["求购", "求收", "求一台", "求一辆", "预算", "谁有", "有没有"].iter().any(|lead| body.starts_with(lead)) {
        return None;
    }
    let original_title = model_without_amount(&listing_title(text, &brand));
    let bad_suffix = ["有没有", "要不要", "谁要", "个人户", "车主要", "原漆", "一手", "原版"];
    let end = bad_suffix.iter().filter_map(|phrase| original_title.find(phrase)).min().unwrap_or(original_title.len());
    let title = original_title[..end].trim_end();
    let title = if title.is_empty() || title == brand || title == format!("{brand}实拍") {
        format!("{brand} · 车型待核实")
    } else if !title.contains(&brand) { format!("{brand} {title}") }
    else { title.to_owned() };
    let quote = listing_price(text);
    let price = quote.as_deref().and_then(|value| {
        let plain = value.trim_start_matches("批发");
        if let Some(v) = plain.strip_suffix('万') { v.parse::<f64>().ok() }
        else { plain.strip_suffix('元')?.parse::<f64>().ok().map(|n| n / 10_000.0) }
    });
    let km = mileage.captures(text).and_then(|cap| {
        let main = cap[1].parse::<f64>().ok()?;
        let thousands = cap.get(3).and_then(|m| m.as_str().parse::<f64>().ok()).unwrap_or(0.0);
        Some(if cap.get(2).is_some() { main + thousands / 10.0 } else { main / 10_000.0 })
    });
    let highlights = listing_specs(text).collect::<Vec<_>>();
    if listing.photo_msgs.is_empty() && quote.is_none() && km.is_none() && highlights.len() < 2 {
        return None;
    }
    let text_key: String = text.split_whitespace().collect();
    let content = format!("{}\n{}\n{text_key}", day, listing.sender_name);
    let id = format!("{:x}", Sha256::digest(content.as_bytes()));
    let candidates = listing.photo_msgs.iter().map(|m| json!({
        "localId": m.local_id, "timestamp": m.create_time
    })).collect::<Vec<_>>();
    let details = json!({
        "source": "黑小虎社群", "sourceMessageId": listing.source_id,
        "quoteText": quote, "highlights": highlights,
        "vehicleText": text, "candidatePhotos": candidates, "photos": listing.photo_paths,
        "availability": "在售状态待核实"
    });
    let state = if candidates.is_empty() { "无关联图片" }
        else if !verified { "待核验" }
        else if listing.photo_paths.is_empty() { "未找到合格实拍" }
        else { "已核验实拍" };
    let val = |n: Option<f64>| n.filter(|x| x.is_finite()).map_or("NULL".into(), |x| x.to_string());
    let row = format!("INSERT INTO products VALUES ('{id}','{day}',{},'{}','{}',{},{},'{state}',{},1,'{}');",
        listing.source_time, sql(&title), sql(&brand), val(price), val(km), candidates.len(), sql(&details.to_string()));
    Some((id, row))
}

pub(crate) fn run(core: &SharedCore, conn: &WcdbConnection, session: &SessionSummary) -> Result<()> {
    let folder = Path::new(r"F:\ai-content-lab\data\黑小虎-历史车源");
    fs::create_dir_all(folder)?;
    let destination = folder.join("车辆商品库.sqlite");
    initialize(&destination)?;
    let account = tracememo_core::discovery::account_id_hash(&conn.account_root);
    let sid = sql(&session.username);
    let archive = &core.warehouse.db_path;
    let limits = query_sqlite_rows(archive, &format!(
        "SELECT min(stamp) AS first, max(stamp) AS last FROM studio_messages          WHERE account='{account}' AND session='{sid}'"
    ))?;
    let limits = limits.first().context("没有找到黑小虎历史归档")?;
    let date = |key| limits.get(key).and_then(SqlVal::as_i64)
        .and_then(|ts| Local.timestamp_opt(ts, 0).single()).map(|dt| dt.date_naive())
        .context("没有归档时间");
    let first = date("first")?;
    let mut day = date("last")?;
    let verify_images = std::env::var_os("TRACEMEMO_HISTORY_VERIFY_IMAGES").is_some();
    let mileage = regex::Regex::new(r"(?i)([0-9]+(?:\.[0-9]+)?)\s*(万)?(?:\s*([0-9])千)?\s*(?:多|余|来)?\s*(?:公里|千米|km)")?;
    let refresh_text = std::env::var_os("TRACEMEMO_HISTORY_REFRESH_TEXT").is_some();
    let mut done = 0;
    let mut included = 0;
    loop {
        let status = query_sqlite_rows(&destination, &format!(
            "SELECT products, images_complete FROM processing_days WHERE post_date='{day}'"
        ))?;
        let already = !refresh_text && status.first().is_some_and(|row| !verify_images ||
            row.get("images_complete").and_then(SqlVal::as_i64) == Some(1));
        if !already {
            let start = stamp(day)?;
            let end = stamp(day.succ_opt().context("日期溢出")?)?;
            let messages = read_messages(archive, &account, &sid, start - 150, end + 150)?;
            let mut dossier = analyze_product_history(&session.display_name, &messages, &day.to_string());
            dossier.featured_listings.retain(|car| car.source_time >= start && car.source_time < end);
            if verify_images {
                let work = WorkDir::create(&core.app_data_dir)?;
                select_blackboard_photos(conn, &mut dossier.featured_listings, &work.0,
                    &core.app_data_dir.join("studio-vehicle-photos-v1"), true)?;
            }
            let mut seen = HashSet::new();
            let mut transaction = format!("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE; DELETE FROM products WHERE post_date='{day}';");
            for listing in &dossier.featured_listings {
                let Some((id, row)) = build_product(day, listing, &mileage, verify_images) else { continue; };
                if seen.insert(id) { transaction.push_str(&row); }
            }
            let count = seen.len();
            write!(transaction, "INSERT OR REPLACE INTO processing_days VALUES ('{day}',{count},{}); COMMIT;", i32::from(verify_images))?;
            exec_sqlite_rw(&destination, &transaction)?;
            done += 1;
            included += count;
            println!("{day} | {} | {count} 条商品 | 已提交 {done} 天", if verify_images { "图片核验" } else { "文本清洗" });
        }
        if day <= first { break; }
        day = day.pred_opt().context("日期溢出")?;
    }
    println!("本轮提交 {done} 天、{included} 条商品 | {}", destination.display());
    Ok(())
}


