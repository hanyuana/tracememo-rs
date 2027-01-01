# 任务：新增「社群日报·黑板解读」竖屏视频生成器（模仿抖音"源头信息哥"研报解读风格）

参考帧（可用 read 不了图片就按下面描述）：C:\Users\yuan\.gemini\antigravity\brain\afb2a9cb-dd5b-4888-b7de-0adce384bfde\scratch\ref\f30.jpg

## 参考风格（必须还原）
- 9:16 竖屏，输出 720x1280，25fps，H.264 mp4（crf 20, yuv420p, +faststart），时长约 60-110 秒。
- 背景：深海军蓝渐变（#0B1F3F → #0A1730），中心略亮的径向光晕。
- 顶部固定标题区（整片不变）：
  - 品牌字 "黑心虎社群"（黄色 #FFD23F，深色描边，小号 ~34px，居中，y≈110）。
  - 两行超大标题，亮黄 #FFC928，粗体 ~76px，带深色描边/阴影，例如 "二手车捡漏日报" / "精选车源 行情透视"。
  - 黄色信息条（#FFC928 圆角矩形底，深蓝字 ~24px）："日报日期：2026.11.28  解读时长：01:32"（时长按实际音频算）。
- 中部"黑板"面板：y≈410~750，全宽，墨绿渐变（#1E3B30→#16302A），上下各一条深棕木框（#3A2A20，8px）。
  - 面板顶部白色粗体小标题（≤8 个字，~40px），每个场景一句短语，如 "价格又松动了"、"三台车值得看"。
  - 面板内是**粉笔黄线稿**（#F2E2A0，stroke-width 4，round cap，无填充）图标/示意图，进入场景后 1.2 秒内用 stroke-dasharray/dashoffset 逐笔"画出来"；
  - 图标下方小号标签文字（~22px，粉笔黄或浅红 #F87171 表示风险），在线稿画完后淡入。
- 下部字幕：y≈800 居中，白色粗体 ~38px，单行（超长自动缩字号或换两行），按 TTS 句子切换。
- 右下/底部吉祥物贴纸位：文字贴纸 "关注黑心虎❤每日捡漏"（黄字+粉红心，深描边），轻微上下浮动（sin 动画）。
- 片头 1.5 秒：标题区从模糊/透明淡入放大（scale 0.9→1，opacity 0→1）。片尾 2 秒：黑板上写 "明天见" + 免责声明小字 "个人观点，仅供参考"。
- 场景切换：黑板内容 0.25 秒淡出→新内容画出。

## 实现要求
1. 新建 `crates/tracememo-native/src/explainer_video.rs`，并在 `main.rs` 中 `mod explainer_video;`。先通读 `video_studio.rs`、`poster.rs`（复用 `poster::shared_svg_fontdb()`、usvg/resvg/tiny-skia 渲染方式、Kokoro 批量 TTS 函数 `synthesize_batch_tts` 或等价函数、ffmpeg 路径常量/查找函数），不要重复造轮子，不要引入新的 C 依赖。
2. 数据结构：
   ```rust
   pub struct ExplainerScript { pub brand: String, pub title_line1: String, pub title_line2: String, pub date_label: String, pub scenes: Vec<ExplainerScene> }
   pub struct ExplainerScene { pub heading: String, pub icons: Vec<String> /* 图标 key，1-3 个横排 */, pub labels: Vec<String>, pub risk: bool, pub sentences: Vec<String> /* 旁白句子，每句即一条字幕 */ }
   ```
3. 粉笔线稿图标库（纯 SVG path，viewBox 统一 0 0 100 100）至少 14 个：car、price_tag、chart_up、chart_down、coin_bag、handshake、warning、calendar、location_pin、key、people、fire、scale(天平)、magnifier、arrow_right、check。另外支持特殊 key `"trend:<数字,数字,...>"` 画折线趋势（自动归一化，末端箭头）。
4. 逐笔绘制：每条 path 估算长度（可用 usvg 解析后计算，或用 `pathLength="1"` + `stroke-dasharray="1" stroke-dashoffset="1-p"` 的方式——先确认 usvg 支持 pathLength，不支持就自己用 kurbo/usvg 的 path 段近似求长度）。
5. 音频：每句 sentence 调 Kokoro 合成（中文女声/男声沿用现有默认），拿到每句时长，句间 0.25s 停顿；拼接成一条 wav；可选叠一层很轻的背景 pad（复用现有逻辑，没有就跳过）。时间轴由音频驱动。
6. 渲染：静态层（背景+顶部标题区+木框）只渲染一次成 Pixmap；每帧把静态层拷贝后叠加动态层（黑板内容、字幕、贴纸）。帧 RGBA 通过 stdin 管道写给 ffmpeg：`-f rawvideo -pix_fmt rgba -s 720x1280 -r 25 -i - -i audio.wav -c:v libx264 -crf 20 -pix_fmt yuv420p -c:a aac -b:a 160k -shortest -movflags +faststart out.mp4`。可用 rayon（若已在依赖中）或 std::thread 分批并行渲染帧，保持顺序写入。
7. 对外函数：`pub fn render_explainer_video(script: &ExplainerScript, out_path: &Path, progress: impl Fn(f32, &str)) -> anyhow::Result<PathBuf>`（错误类型按项目现有习惯）。
8. 再提供 `pub fn script_from_magpie_json(json: &str) -> Result<ExplainerScript>` 与一个生成提示词的函数 `pub fn build_magpie_prompt(daily_digest_text: &str) -> String`，要求 LLM 输出上述结构 JSON（5-8 个场景，每场景 heading≤8 字、2-4 句旁白、每句≤22 字、icons 只能从图标库 key 中选），内容为"黑心虎二手车捡漏群"当日车源/行情解读。UI 接入本次不做。
9. 测试：在 explainer_video.rs 里加 `#[test] #[ignore] fn test_explainer_sample_render()`，用硬编码的示例脚本（黑心虎二手车捡漏群 2026.11.28 日报，6 个场景：今日概况(people,chart_up)、价格松动(price_tag, trend:18,17.5,16.8,16.2)、三台值得看(car,check)、新能源行情(car,chart_down)、避坑提醒(warning,magnifier, risk=true)、明日关注(calendar,arrow_right)），渲染到 `E:\wxliaotian\target\explainer_sample.mp4`。
10. 验证：`cargo test -p tracememo-native --release test_explainer_sample_render -- --ignored --nocapture` 必须通过并生成 mp4；然后用 ffmpeg 抽 3 帧到 `E:\wxliaotian\target\explainer_f1.jpg / f2 / f3`（时间点 0.8s、约 1/3、约 2/3 处）。不要运行 tracememo-native.exe，不要 `cargo build --release` 主程序（避免锁 exe）。
11. 汇报：改了哪些文件、渲染耗时、视频时长、遇到的问题。
