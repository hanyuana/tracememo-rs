# 任务：黑板解读视频 V3 升级——融合「真车实拍原图」+ 紧凑高信息密度节奏

## 背景与痛点（用户反馈 + 审片结论）
V2 样片（explainer_sample.mp4）存在三大核心问题：
1. **没有真车原图**：二手车捡漏日报只画抽象粉笔小汽车，观众看不到真车实拍外观与价格参数，缺乏说服力。
2. **节奏太拖、画面死板**：6 个场景拖到 105 秒（单场景 17 秒），前 1.2 秒画完图标后剩下 15 秒黑板完全静止。
3. **黑板信息量偏空 + 趋势图文字重叠**：纯图标黑板缺大字核心数据；`trend` 曲线末端 `16.2万` 压住箭头、`18万` 贴住纵轴。

## 具体改造要求（仅修改 `crates/tracememo-native/src/explainer_video.rs`）
**编辑纪律**：每次 `edit_file` 保持精简聚焦（每次修改不超过 100 行），分步修改，避免大块替换。

### 1. 数据结构扩展（向后兼容 `#[serde(default)]`）
在 `ExplainerScene` 中新增字段：
- `#[serde(default)] pub photo_paths: Vec<String>`：该场景关联的本地真车实拍原图路径（支持 1~2 张；为空时走粉笔图标模式）。
- `#[serde(default)] pub price_badge: Option<String>`：醒目价格标签，如 `"14.8万"`、`"直降1.8万"`。
- `#[serde(default)] pub highlights: Vec<String>`：2~3 条核心卖点/批注短句（每条 ≤10 字），如 `"21年混动"`、`"4.2万公里"`、`"原版原漆"`。
- `#[serde(default)] pub big_stat: Option<String>`：纯黑板数据页的大号粉笔数字/结论，如 `"18台"`、`"-1.8万"`。

### 2. 「真车实拍贴黑板」渲染模式（当 `photo_paths` 非空且图片能解码时）
在黑板区域（y≈400..880）内，不再画卡通汽车图标，而是渲染**钉在黑板上的真车实拍卡片**：
- **照片解码与缓存**：在渲染循环前用 `image` crate（项目已有依赖）一次性解码所有场景的 `photo_paths`，按 Center-Crop 预缩放/缓存成 RGBA 缓冲（如 540×310 或按需裁剪），避免每帧重复读盘解码！
- **实车相框（黑板中部）**：
  - 居中偏上，宽约 520px、高约 295px（y≈475..770），外围 6px 乳白相纸边框 + 圆角投影 + 顶部中央一个粉笔/胶带小图钉，保留黑板边缘可见，画面风格统一！
  - **Ken Burns 缓慢推近动效**：随场景进度 `t` 从 `1.00` 平滑缩放到 `1.07`（用软件双线性或快速最近邻采样从预加载原图裁剪绘制到帧 Pixmap 上，确保渲染快）。若 `photo_paths.len() >= 2`，在场景中段（50%）切到第 2 张实车图并重新微推近。
  - **琥珀金价格徽章**：若 `price_badge` 有值，叠加在照片右上角（`#F59E0B` 圆角底 + 深色粗体字 ~32px，带轻微缩放弹入动画）。
- **底部粉笔卖点条（y≈795..855）**：
  - 把 `highlights`（最多 3 条）横排或双排显示在照片下方黑板上，格式如 `✓ 21年混动   ✓ 4.2万公里   ✓ 原版原漆`（粉笔黄 `#F2E2A0` 26px，risk=true 时用 `#F87171`），**随场景时间每隔 1.0 秒逐条淡入**，让黑板全程有动态变化！

### 3. 纯黑板场景信息密度升级 + 趋势图防重叠
- 若 `big_stat` 有值，在黑板小标题右侧或图标上方显示醒目大号粉笔荧光黄数字胶囊/标语（如 `18台`、`降1.8万`）。
- 若纯黑板场景也有 `highlights`，同样在图标下方逐条淡入显示，避免画完图标后十几秒一动不动。
- **修复 `trend:` 折线文字重叠**：起点标签（如 `18万`）向右上偏移（不压纵轴），终点标签（如 `16.2万`）放在终点正上方 22px 处且加半透明黑板底衬（不压箭头）。

### 4. 紧凑爆款节奏 + 真实样片测试（`test_explainer_sample_render`）
- 把 `sample_explainer_script()` 改成 **8 个紧凑场景**，每场景只留 **2 句精炼口播**（总时长控制在 **55–72 秒**，平均每场景 7–9 秒）：
  1. `今日概况`（纯黑板，`big_stat: "18台"`，`icons: ["people", "chart_up"]`，`highlights: ["家用车占比高", "询价回暖"]`）
  2. `价格松动`（纯黑板，`big_stat: "降1.8万"`，`icons: ["price_tag", "trend:18,17.5,16.8,16.2"]`）
  3. `捡漏一号·凯美瑞`（**真车实拍**，`price_badge: "14.8万"`，`highlights: ["21年混动", "4.2万公里", "优先验车"]`）
  4. `捡漏二号·途观L`（**真车实拍**，`price_badge: "13.5万"`，`highlights: ["20年两驱", "原版原漆", "冷车试驾"]`）
  5. `捡漏三号·Model Y`（**真车实拍**，`price_badge: "17.6万"`，`highlights: ["23年标续", "电池健康高", "核实权益"]`）
  6. `新能源行情`（纯黑板，`icons: ["car", "chart_down"]`，`highlights: ["对照新车落地价", "核实首任权益"]`）
  7. `避坑提醒`（纯黑板，`risk: true`，`icons: ["warning", "magnifier"]`，`highlights: ["查原始维保记录", "拒绝催款定金"]`）
  8. `明日关注`（纯黑板，`icons: ["calendar", "arrow_right"]`，`highlights: ["跟踪实车成交", "每日群内更新"]`）
- 在测试函数里自动从 `%LOCALAPPDATA%\TraceMemo-RS\media-preview` 找前 3 张较大的 `.jpg`/`.png` 真实群图塞进场景 3、4、5 的 `photo_paths`（若目录为空再从 `video-work\car_*.png` 找），确保样片真正贴出真车实拍原图！
- 同步更新 `build_magpie_prompt` 说明新增字段（`photo_paths` / `price_badge` / `highlights` / `big_stat`）的用法，并保证 `test_explainer_magpie_script` 等单元测试全部通过。

### 5. 验证要求
1. 运行 `cargo test -p tracememo-native --release explainer_video -- --nocapture`（单元测试）。
2. 运行 `cargo test -p tracememo-native --release test_explainer_sample_render -- --ignored --nocapture` 生成 `E:\wxliaotian\target\explainer_sample.mp4`。
3. 用 ffmpeg 抽联系表 `E:\wxliaotian\target\explainer_v3_sheet.jpg`（`tile=6x2` 覆盖全片）、趋势图帧 `E:\wxliaotian\target\explainer_v3_trend.jpg`、真车实拍黑板帧 `E:\wxliaotian\target\explainer_v3_car.jpg`（找场景 3 或 4 的时间点）。
4. **注意**：不要停止或重新构建 `tracememo-native.exe` 主程序。最后用简体中文精简汇报总时长、渲染耗时、使用的实车图和改动要点。
