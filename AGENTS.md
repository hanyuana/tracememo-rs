# AGENTS.md — 迹忆 TraceMemo 交接说明（给 GPT / Codex / 任何接手的 AI）

> 接手前必读本文件 + `GPT_CONTEXT.md` + `GPT_HANDOFF.md` 末尾。用简体中文和用户沟通。

## 1. 项目是什么
纯 Rust 原生 Windows 桌面应用「迹忆 TraceMemo」：解密本机微信 4.x 数据库，分析二手车群车源，自动生成海报和抖音竖屏视频。
- 产物：`target\release\tracememo-native.exe`；桌面快捷方式 `迹忆 TraceMemo.lnk`
- 主力群：`🐯黑小虎🐯二手车捡漏群`（品牌名一律写「黑小虎社群」，**不是黑心虎**）

## 2. 关键文件
| 文件 | 作用 |
|---|---|
| `crates/tracememo-native/src/explainer_video.rs` | **当前主战场**：黑板日报视频渲染（SVG→tiny-skia→FFmpeg 1080×1920）、字幕分页、价格提取 `listing_price`、行情汇总 `market_snapshot`、`build_script_from_dossier` |
| `crates/tracememo-native/src/backend.rs` | `run_blackboard_daily`（选车+取图+调 Magpie）、`select_blackboard_photos`、`draft_lockstep_storyboard`（大模型提示词）、真机测试 `test_live_heixiaohu_blackboard_render` |
| `crates/tracememo-native/src/group_intel.rs` | 群消息→车源识别（`SenderBurst` 分包，75 秒窗口+防串图守卫） |
| `crates/tracememo-native/src/video_studio.rs` | `VideoGenMode`（默认 `BlackboardDaily`）、Kokoro TTS、FFmpeg 工具函数、旧版视频模式 |
| `crates/tracememo-native/src/views_video.rs` | AI 视频工作室界面 |

## 3. 硬约束（违反会直接坏掉）
1. 工具链 `stable-x86_64-pc-windows-gnu`，**没有 gcc/cl.exe**：只能加纯 Rust 依赖，禁止任何需要 C 编译的 `-sys` crate。
2. PowerShell 5.1：**不支持 `&&`**，用 `; if ($LASTEXITCODE -eq 0) { ... }`。
3. `cargo build --release` 前先 `Stop-Process -Name tracememo-native -ErrorAction SilentlyContinue`（否则 exe 被锁）。
4. **不要自己启动 tracememo-native.exe**（后台无窗口进程会占住 redb 锁，导致用户双击闪退）。编完让用户从桌面快捷方式打开。
5. 每次修改保持小步（单次编辑 ≤100 行），改完必须 `cargo check -p tracememo-native --tests` 通过。

## 4. 外部依赖路径
- Magpie 大模型网关：`http://127.0.0.1:3425/v1`（CLI 用 `E:\magpie\magpie.com`）
- Kokoro TTS / Jieba Python：`F:\ai-content-lab\runtime\tts-env\Scripts\python.exe`
- FFmpeg：`D:\ffmpeg-6.0-full_build\ffmpeg-6.0-full_build\bin\ffmpeg.exe`（ffprobe 同目录）
- ComfyUI（仅旧模式需要）：`http://127.0.0.1:8188`

## 5. 验收流程（每次改视频必须走完，不许只跑假样片交差）
```powershell
Set-Location E:\wxliaotian
cargo test -p tracememo-native --release explainer_video -- --nocapture
cargo test -p tracememo-native --release test_live_heixiaohu_blackboard_render -- --ignored --nocapture
# 真机成片：target\live_heixiaohu_v7.mp4 ，然后抽 24 帧联系表逐格检查：
$f="D:\ffmpeg-6.0-full_build\ffmpeg-6.0-full_build\bin\ffmpeg.exe"
& $f -y -i target\live_heixiaohu_v7.mp4 -vf "fps=24/42,scale=270:480,tile=6x4" -frames:v 1 target\live_sheet24.jpg
```
**逐格检查清单**：车图与车型一致（双图是同一台车）、首图是整车外观、无锈铁皮/铭牌/行驶证/截图当主图、无同车系重复、价格牌不乱标（里程/理赔/预期价不是报价）、字幕不劈词不行首标点、品牌是「黑小虎」、片尾是真实行情而非套话。

## 6. 当前进度（截至 2026-11-29 V7）
已完成：黑板日报模式接入客户端；真机全链路测试；预览图回退取图；事故车排除；同品牌去重；逗号分屏字幕；片尾「今日行情透视」。

### 待修问题（V7 真机 24 帧审片发现，按优先级）
1. **非整车照片被当主图**：福特野马第 2 张是**车辆铭牌**，比亚迪宋 Plus 主图是**行驶证/证件照**，锐界首图是**座椅特写**。需在 `select_blackboard_photos` 加「整车外观打分」：排除文字占比高/证件/铭牌/局部特写，外观图排第一；整车图不足 1 张的车源不入选。
2. **4 台车全部「无报价」**：选车时报价优先没生效。`车主15.2交车`、`车主要85000` 这类写法要能识别（已在 `listing_price` 加了 `车主要/交车` 和 4~6 位元→万的换算，**尚未验证**）。选车排序：有报价 > 无报价。
3. **字幕仍劈词**：`大众揽 / 巡380四驱巡游版`。已给 Jieba 加车系自定义词（揽巡、途昂等，**尚未验证**）；更稳妥是车型名整体作为不可拆分 token。
4. **行情透视胶囊用了车商昵称**（「收准新国产吉利发5台」很难看）。已改成「品牌+价位」（如 `奔驰9台·5到10万`），**尚未验证**；同时 `build_script_from_dossier` 里 `market_spoken` 的校验锚点（index 0/2/3）是按旧口播格式写的，需同步更新为新格式「{period}群内共{total}台车源，{brand}占N台，{band}区间最集中。」。
5. 修完重跑第 5 节验收，生成新的真机成片放到用户桌面，并给用户逐台汇报（车型/价格/口播/是否整车图）。

## 7. 与用户协作约定
- 用户额度紧张，重活尽量一次做完，少来回。
- 每次生成的视频**必须自己抽帧看过**再汇报，不能只说"测试通过"。
- 汇报用简体中文，文件用可点击链接。
