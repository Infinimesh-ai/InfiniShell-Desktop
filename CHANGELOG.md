# Changelog

本文档保留历史版本记录并摘录正式版本的关键变更,不保证覆盖所有中间版本。完整版本、资产与验收边界见 [GitHub Releases](https://github.com/Infinimesh-ai/InfiniShell-Desktop/releases)。

## [Unreleased]

- **Agent 对话**：提交提示词时保留随后输入的草稿。流式回复出现重复段落时保留已收到的内容，长回复可以折叠。
- **终端与快捷键**：shell 初始化完成后再发送排队命令，重试时保留原始输入，按 Ctrl+C 可以取消尚未发送的命令。修复 Tab 快捷键识别和 shell 退出后 Agent 仍等待的问题。
- **MCP 与下载**：HTTP/SSE 请求会补上部分 MCP 网关所需的默认 User-Agent，并保留自定义值。修复 TLS 信任链兼容问题，收紧 Node.js 和 Windows Codex 安装包的 ZIP 解压检查。
- **SSH 与 SFTP**：SFTP 浏览和 SSH 管理器的“测试连接”会在认证前校验主机密钥。首次连接请先核对并登记主机指纹。上传和下载使用独占暂存目录，中断时保留原文件；需要手工恢复时会显示暂存路径。
- **版本说明**：在桌面端打开“版本说明”可查看当前安装版本的 GitHub Release。没有正式版本号的构建会打开最新正式版。

## [v0.2026.10.21.15.36.oss_00] — 2026-10-22

- **CLI Agent**:完善受管更新的来源核验与恢复、富输入和父子任务审批;具体 CLI、版本与平台仍按已核验范围支持。
- **Agent 恢复**:修复回退后同一对话无法续问、文件字节与权限恢复、失败后原卡与重试入口丢失,并保留草稿、附件与输入顺序。
- **终端与平台**:修复 Windows SSH 载荷、进程退出死锁、安装卸载的 URI/PATH 处理,以及 Debian 卸载后的命令链接残留。
- **更新与模型**:修复同版/旧版被误判为新版、CLI 模型选择和部分 Responses 工具参数兼容问题,隔离自定义端点的内部请求头。
- **发行范围**:提供 Apple Silicon macOS、Windows x64、Linux x86_64 桌面包和六种 SSH 扩展,共12件资产。macOS DMG 已签名、公证;Windows 安装器为 `NotSigned`。
- **验收边界**:Windows 交互安装及 GUI、Ubuntu GUI 和部分 CLI 矩阵未作为本轮通过项;详情与已知限制见 [正式发布说明](https://github.com/Infinimesh-ai/InfiniShell-Desktop/releases/tag/v0.2026.10.21.15.36.oss_00)。

## [Historical notes]

以下条目原位于旧 `Unreleased` 中,保留为历史摘要;未将它们推定归入上面的正式版本。
后续4–5月条目来自继承的 Zap 历史,其版本比较链接指向仍保有这些 tag 的 `zerx-lab/zap`。

- **跨平台 SSH**:新增 Windows PowerShell 远端探测/bootstrap 与 Windows remote-server 打包、daemon/proxy;新增 Windows 客户端 Rust SSH worker,在单个已认证目标 session 内复用交互终端和 remote-server channel;保留 macOS/Linux、ProxyJump/ProxyCommand 与原生 OpenSSH 安全回退,并引入分阶段 `russh` 后端;修复 Windows OpenSSH 9.5 默认 `SecurityKeyProvider=internal` 误触发回退,为两个可选保护项提供按主机一键启用并让当前连接重新尝试,同时让原生回退继承控制台、显示具体原因与扩展能力边界;修复 Windows PowerShell 到 POSIX 远端时递归 wrapper 与 ControlMaster socket 环境丢失,使 Linux 中间跳点可以继续建立增强 SSH。能力边界与观察清单见 [技术文档](https://github.com/Infinimesh-ai/InfiniShell-Desktop/blob/main/docs/cross-platform-ssh-transport.zh-CN.md)
- **AI / BYOP**:port opencode `applyCaching`,启用 prompt caching;`write_to_long_running_shell_command` 在 line 模式下拒绝嵌入 LF;BYOP LRC monitor fallback 改走 silent subtask;`cancel_execution` 50ms 窗口内 sender 泄漏修复(#134 follow-up,#137)
- **云端剥离 Phase 1–2**:增加 `cloud-disabled` channel 谓词;清理 billing/pricing、referral/reward、cloud sharing dialog UI;退订 RTC UpdateManager;退役 notebook/folder sync queue
- **平台**:修复 Spotlight/Finder/Launchpad 启动 macOS 时的 panic;`run_shell_command` stdout 兜底回退至 command grid
- **基建**:`.gitattributes` 强制 LF;新增 stale bot 与 Claude Code GitHub workflow
- **编辑器**:代码/Markdown 查看器新增 15 种语言语法高亮(Dart、Zig、SCSS、R、Julia、OCaml、Erlang、Nix、Groovy、Solidity、GraphQL、Protobuf、Clojure、Elm、CMake)

## [v2026.05.06.preview] — 2026-05-06

- **AI**
  - 集成 DeepSeek CLI agent,提升 LSP 安装可靠性
  - LSP 改为全局 `enabled_lsp_servers` setting,移除 `/index` 命令与 codebase indexing runtime
  - `/plan` 真实复刻 Plan Mode(system prompt + 工具硬护栏)
  - Agent dynamic tool whitelist、`persist_conversations` setting、auto-approve 下 `ask_user_question` 始终询问
  - BYOP 支持 provider extra headers
- **修复**
  - `apply_file_diffs` schema 从 `const` 改为 `enum` 适配 Gemini
  - SSE 卡顿根因——genai gzip 默认关闭 + workflow 拆分
  - 无云端环境下计划文件夹笔记本立即创建
- **品牌**:logo 与图标改用白色背景;BYOP 模式隐藏 credits/billing UI

## [v2026.05.04.preview] — 2026-05-04

- **SSH Manager**:数据层 + 持久化 + keychain 落地;UI/UX 完整接入(面板 + 中央 Pane + 拖拽 + 折叠 + Connect + Command Palette)
- **AI**:区分模型"无建议"输出并完善提示系统;BYOP 历史多模态扩展到 PDF/audio,opencode 风格 ERROR 替换;UserQuery.context.images 全链路保活
- **UI**:标题栏搜索框可隐藏开关;键位设置编辑态与快捷键徽章对比度修复
- **i18n**:剩余主要界面固定文案汉化;`/model` 默认绑定 `alt-shift-/`
- **修复**:Anthropic adapter 默认带 1M context beta header;BYOP ToolCall 首帧即 emit 占位卡;OpenAI-strict provider 禁回传 `reasoning_content`
- **基建**:CI 修复 `.deb` 构建并启用 PR 测试

## [v2026.05.03.preview(.2/.3/.4)] — 2026-05-03

- **上游同步**:合入大批 warp-upstream commit(tab 跨窗口拖拽、shell 脚本识别、IME cursor、远程服务器初始化重构、SSH remote-server 自动升级、跨窗口 tab drag 等);建立 rerere + `zap-ours` 合并驱动;新增黑名单文档
- **AI / BYOP**:工具参数 type-mismatched 输出的 coerce 层;suspicious backslash 扫描收紧消除 ls/diff 误报
- **i18n**:中文国际化补齐(设置面板等)
- **网站**:GitHub 地址统一为 `zerx-lab/warp`;移动端横向溢出修复
- **修复**:Windows 任务栏 ICO 与上游格式对齐;NLD in terminal 默认 true 恢复中文输入自动入 AI

## [v2026.05.02.preview] — 2026-05-02

- **AI / BYOP**
  - 完成会话压缩闭环——`byop_compaction` 模块、settings 持久化、auto prune、overflow 透传,1:1 复刻 opencode
  - reasoning effort 从 provider settings 迁移到输入框 picker
  - 多模态附件能力接入 BYOP 路径
  - 本地 BYOP webfetch / websearch 与 Exa 集成
  - 按模型标识选择系统提示模板,新增多份模板
- **隐私 / 云端剥离**
  - 物理删 P4 易剥离死代码(anonymous_id / EXPERIMENT_ID_HEADER / settings 同步 / app_focus)
  - 切断闭源遥测、Sentry、anonymous_id、Settings 同步四条外发链路
  - 三个隐私开关默认值 true → false
  - `cloud_conversations` 两波清理(UI / 隐私 / FeatureFlag / AIClient / cargo feature)
- **重构**:移除 blocklist 人工智能响应评分及埋点;移除 `agent_attribution` 与 Oz changelog toggle
- **CI**:周构建改为正式发布并规范 tag

## [v2026.05.01.preview] — 2026-05-01

- **云端剥离**:物理删 6 个云端 LLM tool + child_agent + orchestration;物理删 share modal 三件套与 billing denied modal;website 换单色 logo
- **AI**
  - Workflow Autofill 接入 BYOP one-shot
  - BYOP LRC 后续轮持续注入上下文 + sanitize 强化 + 控制键 token
  - 聊天流增加远程登录会话提示与推理回传
  - genai 错误映射细化为 Stream / Other variants
  - chat stream adapter,修复 ToolCall None 处理
- **平台**:`warpui_core` 避免重复扫描系统字体;同步命令无条件禁用 pager,改用 `PAGER=cat` 保留真实退出码
- **网站**:全站组件与 i18n 重构,Tailwind 与全局样式同步

## [v2026.04.30.oss] — 2026-04-30

- **CI**:CHANNEL `preview` → `oss`,修 Windows / macOS 构建失败
- **重构**:删除 cloud_mode 残留代码与设置

## [v2026.04.30.preview] — 2026-04-30

Zap 社区分支首个预览版本。

- **品牌与定位**:Zap 改名 + logo 重制 + 社区分支 README
- **BYOP**
  - `async-openai` → `genai`,支持 5 种原生协议显式绑定
  - Providers 子页 + models.dev 数据源 + 快速添加搜索框
  - prompt 模板精简
- **去中心化清理**:移除 `UseComputer` / `RequestComputerUse` 工具、Drive `Create team` / `Join team` 入口、referral 相关代码
- **i18n**:Fluent 基础设施 + 12 个 settings_view 文件翻译;ai / features / teams 三页 i18n 补全
- **网站**:新增 BYOP 落地页(Astro + Tailwind, 中英双语);响应式优化
- **AI**:CJK 输入分类、reasoning 拆分、BYOP tool_call 诊断、LRC tag-in 合成虚拟 subagent + 浮窗 spawn 链路
- **CI**:Release 显式声明 `contents: write` 权限修 403

[Unreleased]: https://github.com/Infinimesh-ai/InfiniShell-Desktop/compare/v0.2026.10.21.15.36.oss_00...HEAD
[v0.2026.10.21.15.36.oss_00]: https://github.com/Infinimesh-ai/InfiniShell-Desktop/releases/tag/v0.2026.10.21.15.36.oss_00
[v2026.05.06.preview]: https://github.com/zerx-lab/zap/compare/v2026.05.04.preview...v2026.05.06.preview
[v2026.05.04.preview]: https://github.com/zerx-lab/zap/compare/v2026.05.03.preview.4...v2026.05.04.preview
[v2026.05.03.preview(.2/.3/.4)]: https://github.com/zerx-lab/zap/compare/v2026.05.02.preview...v2026.05.03.preview.4
[v2026.05.02.preview]: https://github.com/zerx-lab/zap/compare/v2026.05.01.preview...v2026.05.02.preview
[v2026.05.01.preview]: https://github.com/zerx-lab/zap/compare/v2026.04.30.oss...v2026.05.01.preview
[v2026.04.30.oss]: https://github.com/zerx-lab/zap/compare/v2026.04.30.preview...v2026.04.30.oss
[v2026.04.30.preview]: https://github.com/zerx-lab/zap/releases/tag/v2026.04.30.preview
