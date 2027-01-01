# 迹忆 TraceMemo 协作上下文（Antigravity ⇄ GPT-6.2 交替开发）

## 项目
- 纯 Rust 原生 Windows 桌面应用，workspace：`crates/tracememo-core`、`tracememo-memory`、`tracememo-magpie`、`tracememo-native`。
- 产物：`E:\wxliaotian\target\release\tracememo-native.exe`；桌面快捷方式 `C:\Users\yuan\Desktop\迹忆 TraceMemo.lnk`。
- 功能：微信 4.x SQLCipher + WAL 实时解密（wcdb_api.dll FFI）、V4 .dat 图片解密、群视频 mp4 解析；RamGovernor + redb 认知记忆（`%LOCALAPPDATA%\TraceMemo-RS\cognitive_memory.redb`）；群情报/车源分析 `group_intel.rs`；海报工作室 `poster.rs`/`views_poster.rs`；AI 视频工作室 V4 `video_studio.rs`/`views_video.rs`/`backend.rs`。
- 视频链路：Magpie(`http://127.0.0.1:3425/v1`) 写分镜 → ComfyUI(`http://127.0.0.1:8188`，当前 Wan 2.1 T2V 1.3B + Fun-Inpaint 1.3B I2V，16fps WEBM) → Kokoro v1.0 ONNX TTS(`F:\ai-content-lab\runtime\tts-env\Scripts\python.exe`) → FFmpeg 6.0(`D:\ffmpeg-6.0-full_build\ffmpeg-6.0-full_build\bin\ffmpeg.exe`) 合成。
- ComfyUI 安装：`E:\Comfy-Desktop\ComfyUI-Installs\ComfyUI\ComfyUI`（venv：`...\ComfyUI\.venv\Scripts\python.exe`），共享模型路径配置 `C:\Users\yuan\AppData\Roaming\Comfy Desktop\instance-model-paths\inst-1794555978538.yaml`。

## 硬件
RTX 4060 Laptop 8GB 显存、32GB 内存、i9-12900HX、Windows。

## 硬约束
- 工具链 `stable-x86_64-pc-windows-gnu`，无 gcc/cl.exe：**只能用纯 Rust 依赖**，禁止引入需要 C 编译的 `-sys` crate。
- PowerShell 5.1：不支持 `&&`，用 `; if ($LASTEXITCODE -eq 0) { ... }`。
- `cargo build --release` 前先 `Stop-Process -Name tracememo-native -ErrorAction SilentlyContinue`（否则 exe 被锁）；**不要自己启动 tracememo-native.exe**（会在无界面会话里占用 redb 锁），让用户从桌面快捷方式打开。
- 与用户沟通用简体中文，标识符/路径保持英文。

## 当前进行中的任务
- 评估/升级视频模型：Wan 2.2 I2V A14B GGUF Q4_K_M（High/Low Noise 双模型）+ lightx2v 4 步 LoRA，需装 ComfyUI-GGUF 节点；
  改 `build_wan21_fun_i2v_workflow`、`probe_comfy_status`、`submit_and_wait_comfy_video`。8GB 显存需 `--lowvram`、480×672、25 帧起步，必要时降 Q3_K_M。
  状态：方案已出，**等待用户确认"开始"**。

## 交接日志
每次 GPT 任务的结果会自动追加到 `E:\wxliaotian\GPT_HANDOFF.md`，开工前请先阅读其最近内容。
