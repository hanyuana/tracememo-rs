use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, ScrollArea, Stroke,
    TextureHandle, Ui, Vec2,
};
use tracememo_core::SessionSummary;
use tracememo_magpie::MagpieStatus;

use crate::annual_report::{
    AiProviderConfig, AiProviderKind, AnnualReport, AnnualScope, AnnualTheme, ReportPeriod,
};
use crate::full_history::FullPmVault;
use crate::icons::{draw_icon, Icon};
use crate::theme::{card_frame, pill_tag, primary_btn, segmented_bar, subtle_btn, Palette};

pub enum AnnualAction {
    None,
    GenerateReport,
    RenderPoster,
    ExportPosterPng,
    ExportHtml,
    SaveAiConfig,
    GenerateAiCommentary,
    GenerateSelfProfile,
    FullPmStartIndex,
    FullPmPauseIndex,
    FullPmSynthLife,
    FullPmSynthSelf,
    FullPmExportHtml,
    FullPmClearCache,
}

#[allow(clippy::too_many_arguments)]
pub fn render_annual_view(
    ui: &mut Ui,
    pal: &Palette,
    sessions: &[SessionSummary],
    magpie: Option<&MagpieStatus>,
    selected_model: &mut String,
    ai_cfg: &mut AiProviderConfig,
    period: &mut ReportPeriod,
    selected_year: &mut i32,
    scope: &mut AnnualScope,
    target_username: &mut String,
    target_search: &mut String,
    theme: &mut AnnualTheme,
    generating: bool,
    progress_text: &str,
    generating_ai: bool,
    report: Option<&AnnualReport>,
    poster_tex: Option<&TextureHandle>,
    saved_hint: Option<&str>,
    full_vault: &FullPmVault,
    full_indexing: bool,
    full_synthesizing: bool,
    full_progress: &str,
) -> AnnualAction {
    let mut act = AnnualAction::None;

    ui.columns(2, |cols| {
        // 左栏：配置与可视化数据面板
        ScrollArea::vertical()
            .id_salt("annual_left_scroll")
            .auto_shrink([false, false])
            .show(&mut cols[0], |ui| {
                card_frame(pal).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        draw_icon(ui, Icon::Sparkle, 20.0, pal.accent);
                        ui.label(
                            RichText::new("微信时光总结 · 本周 / 本月 / 本年")
                                .size(17.5)
                                .color(pal.text_primary)
                                .strong(),
                        );
                        pill_tag(ui, "纯 Rust 本地离线", pal.accent_soft, pal.accent);
                    });
                    ui.add_space(10.0);

                    ui.horizontal_wrapped(|ui| {
                        segmented_bar(
                            ui,
                            pal,
                            period,
                            &[
                                (ReportPeriod::ThisWeek, "本周总结"),
                                (ReportPeriod::ThisMonth, "本月总结"),
                                (ReportPeriod::ThisYear, "本年总结"),
                                (ReportPeriod::CustomYear, "历年回顾"),
                                (ReportPeriod::FullPrivateHistory, "全量私聊"),
                            ],
                        );
                        if *period == ReportPeriod::CustomYear {
                            egui::ComboBox::from_id_salt("annual_year_combo")
                                .width(88.0)
                                .selected_text(format!("{selected_year} 年"))
                                .show_ui(ui, |ui| {
                                    for y in (2023..=2027).rev() {
                                        ui.selectable_value(selected_year, y, format!("{y} 年"));
                                    }
                                });
                        }
                    });

                    ui.add_space(8.0);
                    // AI 引擎直连配置（支持 DeepSeek 官方直连 / 任意 OpenAI 兼容接口 / 本机 Magpie）
                    Frame::NONE
                        .fill(pal.bg_subtle)
                        .stroke(Stroke::new(1.0_f32, pal.hairline))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            let mut ai_changed = false;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("AI 深度引擎:").size(12.5).color(pal.text_secondary).strong());
                                if segmented_bar(
                                    ui,
                                    pal,
                                    &mut ai_cfg.provider,
                                    &[
                                        (AiProviderKind::DeepSeek, "DeepSeek 直连"),
                                        (AiProviderKind::CustomOpenAi, "自定义 API"),
                                        (AiProviderKind::LocalMagpie, "本机 Magpie"),
                                    ],
                                ) {
                                    if ai_cfg.provider == AiProviderKind::DeepSeek {
                                        ai_cfg.base_url = "https://api.deepseek.com/v1".into();
                                        if ai_cfg.model.trim().is_empty()
                                            || !matches!(ai_cfg.model.as_str(), "deepseek-flash" | "deepseek-v4-pro")
                                        {
                                            ai_cfg.model = "deepseek-flash".into();
                                        }
                                    }
                                    ai_changed = true;
                                }
                            });
                            ui.add_space(6.0);
                            match ai_cfg.provider {
                                AiProviderKind::DeepSeek => {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new("API Key:").size(12.0).color(pal.text_secondary));
                                        let resp = ui.add(
                                            egui::TextEdit::singleline(&mut ai_cfg.api_key)
                                                .password(true)
                                                .desired_width(175.0)
                                                .hint_text("粘贴 sk-...（本地保存）"),
                                        );
                                        if resp.changed() {
                                            ai_changed = true;
                                        }
                                        let is_pro = ai_cfg.model == "deepseek-v4-pro";
                                        if ui.selectable_label(!is_pro, "Flash 1214（推荐）").clicked() && is_pro {
                                            ai_cfg.model = "deepseek-flash".into();
                                            ai_changed = true;
                                        }
                                        if ui.selectable_label(is_pro, "V4 Pro").clicked() && !is_pro {
                                            ai_cfg.model = "deepseek-v4-pro".into();
                                            ai_changed = true;
                                        }
                                        if ui.checkbox(&mut ai_cfg.enable_thinking, "深度思考").changed() {
                                            ai_changed = true;
                                        }
                                    });
                                    ui.label(
                                        RichText::new("默认直连最新 DeepSeek-V4.1-Flash-1214（1M 上下文·极速低成本），填好 Key 即可秒出深度年终分析")
                                            .size(11.0)
                                            .color(pal.text_muted),
                                    );
                                }
                                AiProviderKind::CustomOpenAi => {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Base URL:").size(12.0).color(pal.text_secondary));
                                        if ui.add(egui::TextEdit::singleline(&mut ai_cfg.base_url).desired_width(210.0).hint_text("https://api.siliconflow.cn/v1")).changed() {
                                            ai_changed = true;
                                        }
                                    });
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Model:").size(12.0).color(pal.text_secondary));
                                        if ui.add(egui::TextEdit::singleline(&mut ai_cfg.model).desired_width(135.0).hint_text("deepseek-chat")).changed() {
                                            ai_changed = true;
                                        }
                                        ui.label(RichText::new("Key:").size(12.0).color(pal.text_secondary));
                                        if ui.add(egui::TextEdit::singleline(&mut ai_cfg.api_key).password(true).desired_width(120.0).hint_text("sk-...")).changed() {
                                            ai_changed = true;
                                        }
                                    });
                                }
                                AiProviderKind::LocalMagpie => {
                                    if let Some(mp) = magpie {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("Magpie 模型:").size(12.0).color(pal.text_secondary));
                                            egui::ComboBox::from_id_salt("annual_model_combo")
                                                .width(210.0)
                                                .selected_text(if selected_model.is_empty() {
                                                    "自动优选模型"
                                                } else {
                                                    selected_model.as_str()
                                                })
                                                .show_ui(ui, |ui| {
                                                    ui.selectable_value(selected_model, String::new(), "自动优选模型");
                                                    for m in &mp.models {
                                                        ui.selectable_value(
                                                            selected_model,
                                                            m.id.clone(),
                                                            format!("{} · {}", m.provider, m.display_name),
                                                        );
                                                    }
                                                });
                                        });
                                    } else {
                                        ui.label(RichText::new("未检测到本机 Magpie，建议切换上方「DeepSeek 直连」").size(11.5).color(pal.text_muted));
                                    }
                                }
                            }
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("采样档位:").size(12.0).color(pal.text_secondary));
                                if !matches!(ai_cfg.max_samples, 500 | 1000 | 3000 | 5000) {
                                    ai_cfg.max_samples = 1000;
                                }
                                if segmented_bar(
                                    ui,
                                    pal,
                                    &mut ai_cfg.max_samples,
                                    &[
                                        (500, "500条"),
                                        (1000, "1000条"),
                                        (3000, "3000条(分批)"),
                                        (5000, "5000条(分批)"),
                                    ],
                                ) {
                                    ai_cfg.deep_mode = true;
                                    ai_changed = true;
                                }
                            });
                            if ai_cfg.max_samples >= 3000 {
                                ui.label(
                                    RichText::new("自动按每批 ≤1000 条分段精读再汇总成 2000字+ 终极长文，任何 128K+ 模型都不会爆上下文")
                                        .size(11.0)
                                        .color(pal.text_muted),
                                );
                            }
                            if ai_changed {
                                act = AnnualAction::SaveAiConfig;
                            }
                        });

                    if *period == ReportPeriod::FullPrivateHistory {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new("仅扫描全部好友私聊（自动过滤群聊与系统号）· 本地去噪连发合并 · 按月精读并永久缓存，支持随时暂停与断点续跑")
                                .size(12.0)
                                .color(pal.text_secondary),
                        );
                        ui.add_space(8.0);
                        ui.columns(3, |c| {
                            mini_kpi(&mut c[0], pal, "已缓存月度批次", &format!("{} 批", full_vault.digests.len()));
                            mini_kpi(&mut c[1], pal, "已精读合并私聊", &format!("{} 条", full_vault.total_cached_msgs()));
                            mini_kpi(&mut c[2], pal, "覆盖私聊会话", &format!("{} 个", full_vault.last_scanned_sessions));
                        });
                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            if full_indexing {
                                if subtle_btn(ui, pal, "暂停建库（已跑进度自动保留）").clicked() {
                                    act = AnnualAction::FullPmPauseIndex;
                                }
                            } else if primary_btn(
                                ui,
                                pal,
                                if full_vault.digests.is_empty() {
                                    "开始全量私聊建库"
                                } else {
                                    "继续 / 增量同步建库"
                                },
                            )
                            .clicked()
                            {
                                act = AnnualAction::FullPmStartIndex;
                            }

                            if !full_vault.digests.is_empty() {
                                ui.add_enabled_ui(!full_synthesizing && !full_indexing, |ui| {
                                    if primary_btn(
                                        ui,
                                        pal,
                                        if full_synthesizing { "汇总中..." } else { "生成全量人生总评" },
                                    )
                                    .clicked()
                                    {
                                        act = AnnualAction::FullPmSynthLife;
                                    }
                                    let self_btn = egui::Button::new(
                                        RichText::new(if full_synthesizing { "剖析中..." } else { "100% 全量自我剖析" })
                                            .size(13.0)
                                            .color(Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(pal.ai_indigo)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(99))
                                    .min_size(Vec2::new(0.0, 34.0));
                                    if ui.add(self_btn).clicked() {
                                        act = AnnualAction::FullPmSynthSelf;
                                    }
                                });
                                if subtle_btn(ui, pal, "导出全量 HTML").clicked() {
                                    act = AnnualAction::FullPmExportHtml;
                                }
                                if !full_indexing && subtle_btn(ui, pal, "清空缓存").clicked() {
                                    act = AnnualAction::FullPmClearCache;
                                }
                            }
                        });
                        if !full_progress.is_empty() {
                            ui.add_space(8.0);
                            ui.label(RichText::new(full_progress).size(12.0).color(pal.accent));
                        }
                        if let Some(hint) = saved_hint {
                            ui.add_space(6.0);
                            pill_tag(ui, &format!("已保存：{hint}"), pal.accent_soft, pal.accent);
                        }
                    } else {
                    ui.add_space(10.0);
                    let mode_changed = segmented_bar(
                        ui,
                        pal,
                        scope,
                        &[
                            (AnnualScope::AllFriendsOnly, "仅好友私聊"),
                            (AnnualScope::AllWechat, "全部微信"),
                            (AnnualScope::SingleFriend, "单个好友"),
                            (AnnualScope::SingleGroup, "单个群聊"),
                        ],
                    );
                    if mode_changed {
                        target_search.clear();
                        if matches!(*scope, AnnualScope::SingleFriend | AnnualScope::SingleGroup) {
                            let want_group = *scope == AnnualScope::SingleGroup;
                            let valid = sessions.iter().any(|s| {
                                s.username == *target_username
                                    && (s.is_group || s.username.ends_with("@chatroom")) == want_group
                            });
                            if !valid {
                                if let Some(first) = sessions.iter().find(|s| {
                                    (s.is_group || s.username.ends_with("@chatroom")) == want_group
                                        && !s.username.starts_with("gh_")
                                        && !s.username.starts_with("weixin")
                                }) {
                                    *target_username = first.username.clone();
                                }
                            }
                        }
                    }

                    if matches!(*scope, AnnualScope::SingleFriend | AnnualScope::SingleGroup) {
                        let want_group = *scope == AnnualScope::SingleGroup;
                        let kw = target_search.trim().to_ascii_lowercase();
                        let filtered: Vec<&SessionSummary> = sessions
                            .iter()
                            .filter(|s| {
                                (s.is_group || s.username.ends_with("@chatroom")) == want_group
                                    && !s.username.starts_with("gh_")
                                    && !s.username.starts_with("weixin")
                                    && (kw.is_empty() || s.display_name.to_ascii_lowercase().contains(&kw))
                            })
                            .collect();
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if want_group { "选择群聊:" } else { "选择好友:" })
                                    .size(13.0)
                                    .color(pal.text_secondary),
                            );
                            ui.add(
                                egui::TextEdit::singleline(target_search)
                                    .desired_width(110.0)
                                    .hint_text("筛选名称…"),
                            );
                            let cur_label = sessions
                                .iter()
                                .find(|s| s.username == *target_username)
                                .map(|s| s.display_name.as_str())
                                .unwrap_or(if want_group { "请选择群聊" } else { "请选择好友" });
                            egui::ComboBox::from_id_salt("annual_target_combo")
                                .width(200.0)
                                .selected_text(cur_label)
                                .show_ui(ui, |ui| {
                                    for s in filtered.iter().take(120) {
                                        ui.selectable_value(target_username, s.username.clone(), &s.display_name);
                                    }
                                });
                        });
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("海报主题:").size(12.5).color(pal.text_secondary));
                        if segmented_bar(
                            ui,
                            pal,
                            theme,
                            &[
                                (AnnualTheme::MidnightStar, "暗夜星光"),
                                (AnnualTheme::PaperReceipt, "纸上往来"),
                                (AnnualTheme::EmeraldFresh, "清风翠竹"),
                            ],
                        ) && report.is_some()
                        {
                            act = AnnualAction::RenderPoster;
                        }
                    });

                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.add_enabled_ui(!generating, |ui| {
                            if primary_btn(
                                ui,
                                pal,
                                if generating { "正在扫描统计..." } else { "生成时光总结" },
                            )
                            .clicked()
                            {
                                act = AnnualAction::GenerateReport;
                            }
                        });
                        if report.is_some() {
                            ui.add_enabled_ui(!generating_ai, |ui| {
                                if primary_btn(
                                    ui,
                                    pal,
                                    if generating_ai { "AI 分析中..." } else { "AI 深度年度分析" },
                                )
                                .clicked()
                                {
                                    act = AnnualAction::GenerateAiCommentary;
                                }
                                let self_btn = egui::Button::new(
                                    RichText::new(if generating_ai { "剖析中..." } else { "深度剖析我自己" })
                                        .size(13.0)
                                        .color(Color32::WHITE)
                                        .strong(),
                                )
                                .fill(pal.ai_indigo)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(99))
                                .min_size(Vec2::new(0.0, 34.0));
                                if ui.add(self_btn).clicked() {
                                    act = AnnualAction::GenerateSelfProfile;
                                }
                            });
                            if subtle_btn(ui, pal, "导出长图 PNG").clicked() {
                                act = AnnualAction::ExportPosterPng;
                            }
                            if subtle_btn(ui, pal, "导出离线 HTML").clicked() {
                                act = AnnualAction::ExportHtml;
                            }
                        }
                    });

                    if !progress_text.is_empty() {
                        ui.add_space(8.0);
                        ui.label(RichText::new(progress_text).size(12.0).color(pal.accent));
                    }
                    if let Some(hint) = saved_hint {
                        ui.add_space(6.0);
                        pill_tag(ui, &format!("已保存：{hint}"), pal.accent_soft, pal.accent);
                    }
                    }
                });

                if *period == ReportPeriod::FullPrivateHistory {
                    if !full_vault.final_self_portrait.trim().is_empty() {
                        ui.add_space(12.0);
                        card_frame(pal).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                draw_icon(ui, Icon::Sparkle, 16.0, pal.ai_indigo);
                                ui.label(RichText::new("100% 全量深度自我剖析 · 照见自己").size(15.0).color(pal.text_primary).strong());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if subtle_btn(ui, pal, "复制全文").clicked() {
                                        ui.ctx().copy_text(full_vault.final_self_portrait.clone());
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            ui.label(RichText::new(&full_vault.final_self_portrait).size(13.0).color(pal.text_primary));
                        });
                    }
                    if !full_vault.final_life_report.trim().is_empty() {
                        ui.add_space(12.0);
                        card_frame(pal).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                draw_icon(ui, Icon::Sparkle, 16.0, pal.accent);
                                ui.label(RichText::new("全量私聊人生编年史总评").size(15.0).color(pal.text_primary).strong());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if subtle_btn(ui, pal, "复制全文").clicked() {
                                        ui.ctx().copy_text(full_vault.final_life_report.clone());
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            ui.label(RichText::new(&full_vault.final_life_report).size(13.0).color(pal.text_primary));
                        });
                    }
                } else if let Some(r) = report {
                    ui.add_space(12.0);
                    // 核心数据 4 宫格
                    ui.columns(4, |c| {
                        mini_kpi(&mut c[0], pal, "总消息数", &format!("{}", r.total_messages));
                        mini_kpi(&mut c[1], pal, "最长连续不断联", &format!("{} 天", r.max_streak_days));
                        mini_kpi(&mut c[2], pal, "活跃天数", &format!("{} 天", r.active_days));
                        mini_kpi(&mut c[3], pal, "深夜消息", &format!("{} 条", r.night_owl_count));
                    });

                    ui.add_space(12.0);
                    card_frame(pal).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            pill_tag(ui, &format!("年度称号 · {}", r.persona_title), pal.ai_soft, pal.ai_indigo);
                            if !r.reciprocity_label.is_empty() {
                                pill_tag(ui, &r.reciprocity_label, pal.accent_soft, pal.accent);
                            }
                            ui.label(RichText::new(&r.persona_desc).size(12.5).color(pal.text_secondary));
                        });
                        if let Some((day, cnt)) = &r.busiest_day {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!("最热闹的一天：{day}（共 {cnt} 条消息） · 周末活跃 {} 条", r.weekend_messages))
                                    .size(12.5)
                                    .color(pal.text_primary),
                            );
                        }
                        if let Some((t, who, txt)) = &r.latest_night_msg {
                            ui.label(
                                RichText::new(format!("最晚深夜记忆：{t} · {who}：{txt}"))
                                    .size(12.5)
                                    .color(pal.text_muted),
                            );
                        }
                        // 随机时光机明信片（从全年真实聊天切片里抽取高光一句）
                        if !r.ai_samples.is_empty() {
                            ui.add_space(8.0);
                            let idx_id = ui.make_persistent_id("annual_time_machine_idx");
                            let mut cur_idx: usize = ui.data_mut(|d| d.get_temp(idx_id).unwrap_or(0));
                            let sample = &r.ai_samples[cur_idx % r.ai_samples.len()];
                            Frame::NONE
                                .fill(pal.bg_subtle)
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        pill_tag(ui, "时光机明信片", pal.accent_soft, pal.accent);
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if subtle_btn(ui, pal, "换一条记忆").clicked() {
                                                cur_idx = (cur_idx + 1) % r.ai_samples.len();
                                                ui.data_mut(|d| d.insert_temp(idx_id, cur_idx));
                                            }
                                        });
                                    });
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(sample).size(12.5).color(pal.text_primary));
                                });
                        }
                    });

                    if let Some(ref d) = r.duo {
                        ui.add_space(12.0);
                        card_frame(pal).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                draw_icon(ui, Icon::Sparkle, 17.0, pal.ai_indigo);
                                ui.label(
                                    RichText::new(format!("双人关系档案 · 与 {}", d.peer_name))
                                        .size(15.0)
                                        .color(pal.text_primary)
                                        .strong(),
                                );
                                pill_tag(ui, &format!("默契度 {} 分", d.affinity_score), pal.ai_soft, pal.ai_indigo);
                            });
                            ui.add_space(8.0);
                            ui.columns(3, |c| {
                                mini_kpi(&mut c[0], pal, "主动破冰 (我/对方)", &format!("{} / {}", d.my_initiations, d.peer_initiations));
                                mini_kpi(
                                    &mut c[1],
                                    pal,
                                    "平均回复 (我/对方)",
                                    &format!(
                                        "{} / {}",
                                        crate::annual_report::fmt_reply_secs(d.my_avg_reply_secs),
                                        crate::annual_report::fmt_reply_secs(d.peer_avg_reply_secs)
                                    ),
                                );
                                mini_kpi(
                                    &mut c[2],
                                    pal,
                                    "表情包PK · 早晚安",
                                    &format!("{}vs{} · {}/{}", d.my_stickers, d.peer_stickers, d.good_morning_cnt, d.good_night_cnt),
                                );
                            });
                        });
                    }

                    if !r.ai_commentary.trim().is_empty() {
                        ui.add_space(12.0);
                        card_frame(pal).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                draw_icon(ui, Icon::Sparkle, 16.0, pal.ai_indigo);
                                ui.label(RichText::new("AI 深度年度分析").size(14.5).color(pal.text_primary).strong());
                                pill_tag(ui, "已同步至海报与 HTML", pal.ai_soft, pal.ai_indigo);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if subtle_btn(ui, pal, "复制全文").clicked() {
                                        ui.ctx().copy_text(r.ai_commentary.clone());
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            ui.label(RichText::new(&r.ai_commentary).size(13.0).color(pal.text_primary));
                        });
                    }

                    // 专属「自我深度剖析 · 照见自己」卡片（仅基于我本人发出的记录）
                    if r.self_portrait.self_text_msgs > 0 || !r.self_ai_analysis.trim().is_empty() {
                        let sp = &r.self_portrait;
                        let q_rate = sp.question_msgs as f32 / sp.self_text_msgs.max(1) as f32 * 100.0;
                        let e_rate = sp.exclaim_msgs as f32 / sp.self_text_msgs.max(1) as f32 * 100.0;
                        ui.add_space(12.0);
                        card_frame(pal).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                draw_icon(ui, Icon::Sparkle, 16.0, pal.ai_indigo);
                                ui.label(RichText::new("自我深度剖析 · 照见自己").size(14.5).color(pal.text_primary).strong());
                                pill_tag(
                                    ui,
                                    &format!("已采样 {} 条本人原话", sp.self_samples.len()),
                                    pal.ai_soft,
                                    pal.ai_indigo,
                                );
                                if !r.self_ai_analysis.trim().is_empty() {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if subtle_btn(ui, pal, "复制剖析").clicked() {
                                            ui.ctx().copy_text(r.self_ai_analysis.clone());
                                        }
                                    });
                                }
                            });
                            ui.add_space(8.0);
                            ui.columns(4, |c| {
                                mini_kpi(&mut c[0], pal, "我的平均句长", &format!("{:.1} 字", sp.avg_chars_per_msg));
                                mini_kpi(&mut c[1], pal, "提问倾向", &format!("{:.1}%", q_rate));
                                mini_kpi(&mut c[2], pal, "情绪感叹率", &format!("{:.1}%", e_rate));
                                mini_kpi(&mut c[3], pal, "深夜主动发言", &format!("{} 条", sp.self_night_msgs));
                            });
                            if !sp.self_keywords.is_empty() {
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                    ui.label(RichText::new("我的口头禅:").size(12.0).color(pal.text_muted));
                                    for (w, c) in sp.self_keywords.iter().take(10) {
                                        pill_tag(ui, &format!("{w} · {c}"), pal.ai_soft, pal.ai_indigo);
                                    }
                                });
                            }
                            if !r.self_ai_analysis.trim().is_empty() {
                                ui.add_space(10.0);
                                ui.label(RichText::new(&r.self_ai_analysis).size(13.0).color(pal.text_primary));
                            } else {
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("点击上方紫色「深度剖析我自己」按钮，AI 将严格基于你亲口发出的原话、口头禅与表达切换，为你生成 6 维心理与行为画像。")
                                        .size(12.0)
                                        .color(pal.text_muted),
                                );
                            }
                        });
                    }

                    ui.add_space(12.0);
                    card_frame(pal).show(ui, |ui| {
                        if r.period == ReportPeriod::ThisWeek {
                            ui.label(RichText::new("本周 7 天活跃分布").size(14.0).color(pal.text_primary).strong());
                            ui.add_space(6.0);
                            draw_weekday_bars(ui, pal, &r.weekday_counts);
                        } else {
                            ui.label(RichText::new("全年 12 个月活跃分布").size(14.0).color(pal.text_primary).strong());
                            ui.add_space(6.0);
                            draw_monthly_bars(ui, pal, &r.monthly_counts);
                        }
                    });

                    if !r.top_rank.is_empty() {
                        ui.add_space(12.0);
                        card_frame(pal).show(ui, |ui| {
                            ui.label(
                                RichText::new(if r.is_global { "年度最常联系 Top 8" } else { "年度活跃发言 Top 8" })
                                    .size(14.0)
                                    .color(pal.text_primary)
                                    .strong(),
                            );
                            ui.add_space(6.0);
                            let max_c = r.top_rank.first().map(|x| x.1).unwrap_or(1).max(1);
                            for (i, (name, cnt, sent, recv)) in r.top_rank.iter().take(8).enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(format!("{}. {name}", i + 1)).size(12.5).color(pal.text_primary));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("{cnt} 条（发{sent}/收{recv}）"))
                                                .size(12.0)
                                                .color(pal.accent),
                                        );
                                    });
                                });
                                let frac = (*cnt as f32 / max_c as f32).clamp(0.03, 1.0);
                                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), egui::Sense::hover());
                                ui.painter().rect_filled(rect, CornerRadius::same(3), pal.bg_subtle);
                                let fill = Rect::from_min_size(rect.min, Vec2::new(rect.width() * frac, rect.height()));
                                ui.painter().rect_filled(fill, CornerRadius::same(3), pal.accent);
                                ui.add_space(4.0);
                            }
                        });
                    }

                    if !r.top_keywords.is_empty() {
                        ui.add_space(12.0);
                        card_frame(pal).show(ui, |ui| {
                            ui.label(RichText::new("年度高频热词").size(14.0).color(pal.text_primary).strong());
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                for (w, c) in r.top_keywords.iter().take(18) {
                                    pill_tag(ui, &format!("{w} · {c}"), pal.accent_soft, pal.accent);
                                }
                            });
                        });
                    }
                }
            });

        // 右栏：长图海报实时预览 或 全量私聊月度记忆卡片
        ScrollArea::vertical()
            .id_salt("annual_right_scroll")
            .auto_shrink([false, false])
            .show(&mut cols[1], |ui| {
                if *period == ReportPeriod::FullPrivateHistory {
                    card_frame(pal).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("已沉淀月度私聊记忆档案").size(15.0).color(pal.text_primary).strong());
                            pill_tag(ui, &format!("共 {} 批", full_vault.digests.len()), pal.accent_soft, pal.accent);
                        });
                        ui.add_space(8.0);
                        if full_vault.digests.is_empty() {
                            Frame::NONE
                                .fill(pal.bg_subtle)
                                .stroke(Stroke::new(1.0_f32, pal.hairline))
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(24))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("点击左侧「开始全量私聊建库」\n程序会扫描你全部历史好友私聊，先本地去噪合并，再按月逐批精读并永久缓存在本机。\n随时可暂停，下次点继续自动跳过已完成月份。")
                                            .size(13.0)
                                            .color(pal.text_muted),
                                    );
                                });
                        } else {
                            for d in full_vault.digests.values().rev() {
                                Frame::NONE
                                    .fill(pal.bg_subtle)
                                    .stroke(Stroke::new(1.0_f32, pal.hairline))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(&d.month_label).size(13.5).color(pal.text_primary).strong());
                                            pill_tag(
                                                ui,
                                                &format!("{} 条（我发 {}）", d.msg_count, d.self_count),
                                                pal.ai_soft,
                                                pal.ai_indigo,
                                            );
                                        });
                                        ui.add_space(4.0);
                                        ui.label(RichText::new(&d.digest).size(12.2).color(pal.text_secondary));
                                    });
                                ui.add_space(8.0);
                            }
                        }
                    });
                } else {
                card_frame(pal).show(ui, |ui| {
                    ui.label(RichText::new("年度总结长图预览").size(15.0).color(pal.text_primary).strong());
                    ui.add_space(8.0);
                    if let Some(tex) = poster_tex {
                        let avail_w = ui.available_width().clamp(260.0, 520.0);
                        let sz = tex.size_vec2();
                        let h = avail_w * (sz.y / sz.x.max(1.0));
                        ui.vertical_centered(|ui| {
                            ui.image((tex.id(), Vec2::new(avail_w, h)));
                        });
                    } else {
                        Frame::NONE
                            .fill(pal.bg_subtle)
                            .stroke(Stroke::new(1.0_f32, pal.hairline))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(28))
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("点击左侧「生成年终总结」\n跨全部微信历史分片扫描整整一年（1月1日—12月31日）完整记录，无条数截断")
                                            .size(13.5)
                                            .color(pal.text_muted),
                                    );
                                });
                            });
                    }
                });
                }
            });
    });

    act
}

fn mini_kpi(ui: &mut Ui, pal: &Palette, label: &str, val: &str) {
    Frame::NONE
        .fill(pal.bg_card)
        .stroke(Stroke::new(1.0_f32, pal.hairline))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(11.5).color(pal.text_muted));
            ui.label(RichText::new(val).size(17.0).color(pal.text_primary).strong());
        });
}

fn draw_weekday_bars(ui: &mut Ui, pal: &Palette, counts: &[usize; 7]) {
    let labels = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
    let max_c = counts.iter().copied().max().unwrap_or(1).max(1);
    let desired = Vec2::new(ui.available_width(), 96.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let p = ui.painter();
    let step = rect.width() / 7.0;
    for (i, &c) in counts.iter().enumerate() {
        let h = ((c as f32 / max_c as f32) * 64.0).max(3.0);
        let x = rect.min.x + i as f32 * step + step * 0.24;
        let w = (step * 0.52).max(10.0);
        let bar = Rect::from_min_size(egui::pos2(x, rect.max.y - 20.0 - h), Vec2::new(w, h));
        p.rect_filled(bar, CornerRadius::same(4), pal.accent);
        p.text(
            egui::pos2(x + w * 0.5, rect.max.y - 8.0),
            egui::Align2::CENTER_CENTER,
            labels[i],
            egui::FontId::proportional(11.0),
            Color32::from_gray(145),
        );
    }
}

fn draw_monthly_bars(ui: &mut Ui, pal: &Palette, counts: &[usize; 12]) {
    let max_c = counts.iter().copied().max().unwrap_or(1).max(1);
    let desired = Vec2::new(ui.available_width(), 96.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let p = ui.painter();
    let step = rect.width() / 12.0;
    for (i, &c) in counts.iter().enumerate() {
        let h = ((c as f32 / max_c as f32) * 68.0).max(3.0);
        let x = rect.min.x + i as f32 * step + step * 0.2;
        let w = (step * 0.6).max(6.0);
        let bar = Rect::from_min_size(egui::pos2(x, rect.max.y - 20.0 - h), Vec2::new(w, h));
        p.rect_filled(bar, CornerRadius::same(3), pal.accent);
        p.text(
            egui::pos2(x + w * 0.5, rect.max.y - 8.0),
            egui::Align2::CENTER_CENTER,
            format!("{}月", i + 1),
            egui::FontId::proportional(10.5),
            Color32::from_gray(145),
        );
    }
}
