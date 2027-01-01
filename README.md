# TraceMemo-RS（迹忆 · Rust 重构版）

基于 **Tauri v2 + 纯 Rust Workspace** 重写的微信 4.x 本地知识与记忆工作台，彻底摆脱原版 Electron + V8 内存膨胀，并直连本机 **Magpie** 网关实现零 API Key 配置。

## 核心亮点

1. **双层内存架构（`crates/tracememo-memory`）**
   - **System RAM 层**：`SymbolInterner` 将重复 `wxid` / 群 ID 驻留为 4 字节 `SymbolId(u32)`；`RamGovernor` 基于 `moka` 按**真实字节权重**（默认 `64 MB` 预算，支持界面实时调优与一键释放）执行 TinyLFU 淘汰，配合 Windows `GetProcessMemoryInfo` 实时采集物理内存。
   - **AI 三层认知记忆层（纯 Rust `redb` 8MB 页缓存引擎）**：
     - **Tier 1 工作记忆**：有界字符预算滑动窗口，超限自动裁剪旧轮次；
     - **Tier 2 情景分块记忆**：按时间间隔与条数切分微信会话并构建中英文倒排索引，保留 `#local_id` 原话证据；
     - **Tier 3 长期语义记忆**：沉淀人物偏好/承诺待办/关键结论，支持艾宾浩斯时间衰减、访问频次强化、手动置顶与遗忘。
2. **本机 Magpie 免密钥直连（`crates/tracememo-magpie`）**
   - 自动发现本机 `E:\magpie\magpie.com` 与 `~/.config/magpie/gateway.json`（默认 `127.0.0.1:3425`）。
   - 若网关未运行，提问时自动后台无窗口（`CREATE_NO_WINDOW`）唤醒 `magpie serve` 并拉取全部已配置模型。
3. **微信 4.x 免密连接与零泄漏 FFI（`crates/tracememo-core`）**
   - 自动扫描 `xwechat_files` 并用 AES-128-CFB 解密 `global_config` 识别账号；
   - `wx_key.dll` 自动提取 64 位数据库密钥并通过 **Windows DPAPI (`CryptProtectData`)** 绑定系统账户加密保存；
   - `WcdbOwnedCString` 与 `MessageCursorGuard` 基于 RAII 自动释放原生缓冲区与数据库游标。

## 快速运行

```powershell
# 开发模式（热重载前端 + Tauri 窗口）
pnpm dev

# 或直接运行已编译好的原生桌面程序（内置离线演练数据集与本机 Magpie 直连）
.\target\debug\tracememo-rs.exe

# 运行全量单元测试
cargo test -p tracememo-core -p tracememo-memory -p tracememo-magpie
```
