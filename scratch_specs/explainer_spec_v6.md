# 任务：V6 真机根治升级——消灭复读机/丢价格/串图/低清暗图，并用真实「黑小虎二手车捡漏群」全链路实测验收

**严正背景**：我们审查了用户桌面刚用真实群生成的 `TraceMemo_黑板日报_黑小虎二手车捡漏群_20261129_131458_072.mp4` 以及旧模式 `TraceMemo_视频速报_...mp4`，查出 5 个致命真机 Bug（之前只跑硬编码假样片完全没测出来）：
1. **`backend.rs:885` 在 `narration.trim().is_empty()` 时跳过 `draft_lockstep_storyboard`**：用户直接点生成时完全没调用 Magpie 大模型，导致连续 4 台车傻瓜复读 `"来看这台XX。发布信息标注XX，看车时可以逐项核对"`！
2. **`explainer_video.rs` 的 `build_script_from_dossier` 丢弃了 `StoryboardCarScene` 的核心字段**：只读了 `spoken`，把 Magpie 提炼好的 `model_title`、`price_tag`、`spec_tags` 全扔了，自己用死板正则硬切出 `"精选二号 · 车源"`、`"精选三号 · 奔驰"`，且 **4 台车的琥珀金价格牌全部丢失（0 个价格牌）**！
3. **`group_intel.rs:212` 同车商 210 秒无脑合并导致跨车串图**：车商发完奥迪图文，几十秒后发下一台国产车的方向盘图，被塞进了奥迪 `photo_paths`（导致 `实拍 1/2` 是奥迪、`实拍 2/2` 是别的车内饰）！
4. **单位 `4.6万km` 被拆行成 `4.6万` / `km`**；暗光夜拍车图发黑糊成一团；旧模式 `video_studio.rs` 的 `wrap_smart_lines` 出现行首逗号（`, 左前角有过钣金`）。
5. **配置默认模式仍是旧模式**：`VideoStudioConfig` 旧配置文件让客户端默认停在旧模式，且黑板视频 `720×1280` 码率偏低。

**编辑纪律**：每次 `edit_file` 控制在 100 行以内，分步稳妥修改。不要关闭或覆盖正在运行的 `tracememo-native.exe`（等测试抽帧验收后再编主程序）。

---

## 具体改造要求（逐项彻底落实）

### 1. `backend.rs`：`run_blackboard_daily` 永远调用 Magpie 编排真车分镜 + 优选带价格车源
- 在 `run_blackboard_daily`（约 863~906 行）：
  1. 挑选实拍车源时（最多 4 台）：优先挑 `listing.vehicle_text.is_some()` 且文案里含价格线索（如 `万`、`报价`、`批发`、`明盘`、`全款`、`一口价`、`w`、`W`）的车源，不够再补普通带图车源；每台车解密最多 2 张真实相机照片（`decode_and_classify_photo` 返回 `real == true`）。
  2. **删除 `if narration.trim().is_empty() { None }`**！只要入选实拍车源非空，**一律调用 `draft_lockstep_storyboard(&core, &group, &dossier, &cars, &narration, model.as_deref()).await`**，让本地 Magpie 大模型为每一台真实车源提炼 `model_title`、`price_tag`、`spec_tags` 和真人风格车评 `spoken`！
  3. 同时升级 `draft_lockstep_storyboard` 的系统提示词（约 1341 行）：
     - 明确要求每台车的 `spoken` **句式各不相同、严禁套话复读**（第1台从价格切入、第2台从成色里程切入、第3台从配置性价比切入、第4台从家用/代步场景切入），禁止连续使用“来看这台…”或“看车时逐项核对”；
     - `model_title` 必须带具体品牌+车系（如 `"21款 奥迪A4L 豪华动感"`，严禁只写 `"车源"` 或单写品牌 `"奔驰"`）；
     - `price_tag` 简明扼要（如 `"批发8.6万"`、`"11.1万"`，最多 7 字）；
     - 所有里程单位统一写 `"公里"`（严禁写 `"km"`）。

### 2. `explainer_video.rs`：`build_script_from_dossier` 完整消费 `StoryboardCarScene` + 强力二手车价格兜底
- 修改 `build_script_from_dossier` 与 `listing_scene`：
  1. 传入 `Option<&StoryboardCarScene>`（而不是只传 `Option<&str>` 的 spoken！）。
  2. **车型标题 `heading`**：优先取 `sc.model_title`（清洗后取前 13 个字符，拼成 `"精选{number}号 · {clean_title}"`）；若无 `sc` 或标题过短（如只剩 `"车源"`），从原始文案提取品牌+车系关键词，确保标题具体大气！
  3. **开场钩子**：若 `storyboard` 有非空 `intro_spoken` 且 ≤30 字，优先采用（自动把 `km` 转 `公里`）。
  4. **琥珀金价格牌 `price_badge`**：优先取 `sc.price_tag`（非空且含数字或价格词）；若为空，使用**强化版二手车价格正则**从 `vehicle_text` / `summary_line` 全文搜索（不要加行尾 `$` 限制！支持：`(?:报价|标价|一口价|售价|卖价|特价|批发价?|全款|明盘|现价|只要|仅需|[¥￥])\s*[:：]?\s*([0-9]{1,3}(?:\.[0-9]{1,2})?)\s*(?:万|w|W)?` 以及排除公里数后的 `([0-9]{1,3}(?:\.[0-9]{1,2})?)\s*(?:万|w|W)`，统一格式化为 `"11.1万"` / `"批发8.6万"`）！
  5. **卖点 `highlights`**：优先取 `sc.spec_tags`（最多 3 条，全部将 `(?i)km` 替换为 `"公里"`，过滤掉与 `price_badge` 重复的条目）；不足时再用年份/里程补齐。
  6. **口播与字幕 `sentences`**：全局把 `(?i)\b([0-9]+(?:\.[0-9]+)?\s*万?)\s*km\b` 规范化为 `${1}公里`（彻底杜绝 `4.6万` / `km` 断行拆开！）。即使离线兜底（无 Magpie 时），也必须按 `number`（一/二/三/四）使用 **4 套完全不同的自然车评句式**，彻底删除 `"发布信息标注...看车时可以逐项核对"` 这句复读机台词！

### 3. `group_intel.rs`：收紧 `SenderBurst` 边界，彻底杜绝同车商连发多车串图
- 修改 `group_intel.rs`（约 211~227 行）：
  - 将同一发送者合并时间窗从 `210` 秒收紧为 `75` 秒；
  - **关键防串图守卫**：当 `last` 已经同时包含至少一条文本和至少一张照片（`!last.texts.is_empty() && !last.photos.is_empty()`）时：
    - 若新消息是文本且长度 ≥ 8 字（说明开始介绍下一台车），**不合并**，直接开启新 `SenderBurst`！
    - 若新消息是图片且 `m.create_time - last.last_ts > 15`（说明上一台车发完超过 15 秒后又发新车的图），**不合并**，直接开启新 `SenderBurst`！
  - 若 `last.photos.len() >= 6` 且又来新文本，也开启新 `SenderBurst`。

### 4. 画质升级（1080×1920 高清输出 + 暗光夜拍车图自动提亮）+ 修掉 `video_studio.rs` 行首标点 + 默认模式迁移
1. **暗光实车图自动提亮**：在 `explainer_video.rs` 的 `load_photo` 中，计算 RGB 平均亮度 `mean_luma`；若 `mean_luma < 92.0`，对像素做柔和 Gamma 提亮（如 `gamma = (mean_luma / 118.0).clamp(0.68, 0.92)`，即 `v_out = v_in.powf(gamma)`），让夜间拍摄的深色车漆清晰可见且不过曝！
2. **1080×1920 全高清锐利编码**：在 `explainer_video.rs` 调用 FFmpeg 编码时，加上 `-vf scale=1080:1920:flags=lanczos` 并将 `-crf` 设为 `18`（保持内部 720×1280 极速光栅化不降速，由 FFmpeg Lanczos 硬件级高质量放大输出真 `1080×1920` 高码率成品！）。
3. **`video_studio.rs` 修复两处**：
   - `VideoStudioConfig` 增加 `#[serde(default)] pub v6_default_blackboard: bool`；在 `Default` 中设 `mode: VideoGenMode::BlackboardDaily, v6_default_blackboard: true`；在 `VideoStudioConfig::load` 中，若读出的旧配置 `!cfg.v6_default_blackboard`，则自动将 `cfg.mode = VideoGenMode::BlackboardDaily; cfg.v6_default_blackboard = true; cfg.save(app_data_dir);`，确保老用户打开客户端默认就停在最强的「黑板日报解读」模式！
   - `wrap_smart_lines`（约 1036 行）：换行前若下一个 `tok` 是中文或英文标点（`，` `,` `。` `、` `；` `：` `！` `？` `)` `）`），绝不允许放到新行开头——若为逗号/顿号则直接丢弃或并入上一行，彻底消灭 `, 左前角有过钣金` 这种行首逗号！

### 5. 新增真机全链路实测 `test_live_heixiaohu_blackboard_render` 并抽帧验收！
在 `backend.rs` 底部 `#[cfg(test)] mod tests` 中新增 `#[test] #[ignore] fn test_live_heixiaohu_blackboard_render()`：
1. 初始化 `let bridge = BackendBridge::initialize().unwrap();`，扫描本机微信目录并用 `vault.all_saved_keys()` 打开 `WcdbConnection`，写入 `*bridge.core.mode.write() = SourceMode::Live(Arc::new(conn));`。
2. 在 `fetch_sessions()` 中找到 `display_name.contains("黑小虎")` 的群聊（找不到则找消息最多的二手车群），调用 `load_scoped_dossier_blocking` 获取真实 `dossier`。
3. 在 `bridge.rt.block_on(...)` 中直接运行 `run_blackboard_daily(...)`，将生成的真机成品同时复制一份到 `E:\wxliaotian\target\live_heixiaohu_v6.mp4`！
4. 执行该测试：
   `cargo test -p tracememo-native --release test_live_heixiaohu_blackboard_render -- --ignored --nocapture`
   以及原有的 `explainer_video` 单元测试确保无回归。
5. 用 FFmpeg 从真机成品 `E:\wxliaotian\target\live_heixiaohu_v6.mp4` 抽取：
   - `E:\wxliaotian\target\live_v6_sheet.jpg`（6×2 全片联系表）
   - `E:\wxliaotian\target\live_v6_car1.jpg`、`live_v6_car2.jpg`、`live_v6_car3.jpg`（前 3 台真实群车源的画面帧）
6. 用简体中文汇报：真机入选了哪几台车、每台车的标题+价格牌+口播词、视频分辨率与时长、渲染耗时。
