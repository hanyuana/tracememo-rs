# 任务：黑板解读 V4——修正「黑小虎社群」+ 极速黄金3秒开场 + 正式接入迹忆客户端

**编辑纪律**：每次 `edit_file` 控制在 100 行以内，分步稳妥修改，先读相关代码再改。不要停止或覆盖正在运行的 `tracememo-native.exe`（本次用 `cargo check` 和 `cargo test --release` 验证）。

## 1. 彻底修正品牌名（「黑心虎」→「黑小虎」）
- 在 `crates/tracememo-native/src/explainer_video.rs` 中全局排查并替换所有 `"黑心虎"` 为 `"黑小虎"`（包括默认 `brand: "黑小虎社群"`、贴纸、Magpie 提示词、示例脚本、单元测试）。
- 贴纸左侧文字改为动态从 `script.brand` 生成：去掉末尾的 `"社群"` / `"二手车捡漏群"` / `"群"` 后拼成 `"关注{short_brand}"`（如 `"黑小虎社群"` → `"关注黑小虎"`），配合右侧 `"❤每日捡漏"`。

## 2. 解决“前奏太长”：打造抖音黄金 3 秒开场
- 缩短片头淡入：开场标题缩放/淡入动画压缩到 **0.35 秒**；旁白音轨起始延迟压缩到 **0.20 秒**（如果原来在片头垫了 1.5s 静音，请改成 0.20s，实现开口即入题！）。
- 紧凑句间节奏：`GAP_SAMPLES` 从 `SAMPLE_RATE / 4`（0.25s）压缩到 `SAMPLE_RATE * 15 / 100`（0.15s）；`OUTRO_SAMPLES` 从 `2 * SAMPLE_RATE` 压缩到 `SAMPLE_RATE * 12 / 10`（1.2s）。
- 语速支持：新增 `pub fn render_explainer_video_with_config(script: &ExplainerScript, cfg: &VideoStudioConfig, out_path: &Path, progress: impl Fn(f32, &str)) -> Result<PathBuf>`，复用 `cfg.voice_id` 和 `cfg.voice_speed`（原 `render_explainer_video` 内部调用它，默认 `voice_speed = 1.12` 让口播干脆利落）。
- 重排 `sample_explainer_script()` 场景顺序（黄金 3 秒法则，总长约 **45–55 秒**）：
  1. `今日捡漏速报`（**仅 1 句超短钩子，约 3.5 秒**！如 `"黑小虎群里今天新增十八台车，三台价格直接松动，马上看实车"`，`big_stat: "18台 · 降1.8万"`，`icons: ["people", "chart_up"]`）
  2. `捡漏一号·凯美瑞`（第 4 秒左右就立刻切入**真车实拍原图** + `price_badge: "14.8万"` + 卖点逐条打钩）
  3. `捡漏二号·途观L`（**真车实拍原图** + `price_badge: "13.5万"` + 卖点逐条打钩）
  4. `捡漏三号·Model Y`（**真车实拍原图** + `price_badge: "17.6万"` + 卖点逐条打钩）
  5. `价格走势透视`（纯黑板 `big_stat: "降1.8万"` + `icons: ["price_tag", "trend:18,17.5,16.8,16.2"]`，放在实车后做节奏调剂）
  6. `避坑提醒`（纯黑板 `risk: true` + `icons: ["warning", "magnifier"]` + 红色卖点）
  7. `明日关注`（1 句收尾，`icons: ["calendar", "arrow_right"]`）

## 3. 正式接入迹忆客户端「AI 视频工作室」（真车源 100% 精准匹配）
先读取 `video_studio.rs`（`VideoGenMode` 定义）、`views_video.rs`、`backend.rs`（视频渲染分发处），然后按下面接入：
1. **`video_studio.rs`**：在 `VideoGenMode` 中新增变体 `BlackboardDaily`，`label()` 返回 `"黑板日报解读（真车实拍 · 极速推荐）"`。确保 serde 序列化兼容旧配置。
2. **`explainer_video.rs`**：新增 `pub fn build_script_from_dossier(dossier: &crate::group_intel::GroupIntelDossier, group_name: &str, storyboard: Option<&crate::video_studio::VideoStoryboard>) -> ExplainerScript`：
   - `brand`: 若 `group_name` 包含 `"黑小虎"` 则用 `"黑小虎社群"`，否则取清理后的群名（最多 8 字）。
   - `title_line1`: `"二手车捡漏日报"`，`title_line2`: `"精选车源 行情透视"`，`date_label`: 当日日期 `YYYY.MM.DD`。
   - 第 1 幕 `今日捡漏速报`：用 `dossier` 真实统计（消息数/车源数/图片数）拼 1 句 ≤24 字的黄金 3 秒开场钩子。
   - 接下来取 `dossier.featured_listings` 前 3~4 台**带真实照片**的车源（优先选 `photo_paths` 非空的）：每台车一幕，直接绑定该车源自己的 `photo_paths`（最多取 2 张，中途自动切换）、真实价格 `price_badge`（清洗后如 `"14.8万"`）、真实车型标题（如 `"精选一号 · 凯美瑞"`）、真实卖点 `highlights`（从车源年份/里程/亮点标签提取 2~3 条）和口播句子（优先复用 `storyboard` 对应分镜的旁白，没有就根据车源字段自动生成自然口播）——确保**车图、车型、价格 100% 一致**！
   - 后面接 1 幕 `避坑与行情`（纯黑板 `risk: true`）+ 1 幕 `明日关注`。
3. **`backend.rs`**：在触发视频渲染的后台任务中，判断 `cfg.mode == VideoGenMode::BlackboardDaily` 时：
   - **完全跳过 ComfyUI 检查与调用**，直接调用 `explainer_video::build_script_from_dossier` + `explainer_video::render_explainer_video_with_config`，将实时进度转发给前端事件，输出文件名 `TraceMemo_黑板日报_<安全群名>_<时间戳>.mp4`。
4. **`views_video.rs`**：
   - 把 `VideoGenMode::BlackboardDaily` 放在模式下拉框第 1 项。
   - 当选中 `BlackboardDaily` 时，在模式下方显示一行浅色提示：`"极速黑板解读：无需 ComfyUI / 零显存占用，自动贴入群内真车实拍，约 45 秒直出 9:16 竖屏日报"`。

## 4. 验证与抽帧
1. 运行 `cargo check -p tracememo-native --tests` 确认整个客户端编译无错。
2. 运行 `cargo test -p tracememo-native --release explainer_video -- --nocapture`（单元测试全部通过，且新增一个验证 `build_script_from_dossier` 和无 `"黑心虎"` 残留的断言）。
3. 运行 `cargo test -p tracememo-native --release test_explainer_sample_render -- --ignored --nocapture` 生成 `E:\wxliaotian\target\explainer_sample.mp4`。
4. 用 ffmpeg 抽帧：
   - `E:\wxliaotian\target\explainer_v4_sheet.jpg`（6×2 联系表覆盖全片）
   - `E:\wxliaotian\target\explainer_v4_05s.jpg`（0.5s 开场帧）
   - `E:\wxliaotian\target\explainer_v4_5s.jpg`（5.0s 处，验证前 5 秒内已切入真车实拍！）
5. 用简体中文简要汇报：总时长、首台真车出现时间点、渲染耗时、改动文件清单。
