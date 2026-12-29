# 上游精华巡检

本目录记录 InfiniShell 对 `warpdotdev/warp` 的选择性评审与引入决策，关注终端、TUI、Agent、稳定性、性能、安全及跨平台变化。当前发行状态统一见[发布入口](../releases/README.zh-CN.md)。

## 巡检基线

最近一期为 [2026-12-28 评审与移植](2026-12-28.md)，已审上游断点为 `3bc12e761f6bc5f81e3719fb56f51e640429b78f`。本期检查 14 个提交，Unix 本地 shell 启动管道、Cargo 测试目标去重、macOS 依赖安装和集成测试启动与收尾四组改动已合入 `main`。macOS 本机验收覆盖三窗格恢复和 TUI 冷恢复。[双平台专项](2026-12-28.md#双平台验证与主线整合)在 `aaa31d5ed` 通过，Linux 应用与 TUI 1435 项、Windows 1399 项，两端另各通过 6 项驱动测试。Windows 首次清理临时目录失败，原提交单独复跑通过。下一轮从本期断点继续。

[2026-12-21 评审](2026-12-21.md)，已审上游断点为 `44784ab29ae8a3a77b198539978c788b60f6afe4`。本期检查 29 个提交，MCP 结构化成功结果、历史恢复批处理与重放事件分类两组修复已合入 main，同时修复了 TUI 冷恢复时丢失启动状态的问题。macOS 本机验收和 [Linux、Windows 专项预检](https://github.com/Infinimesh-ai/InfiniShell-Desktop/actions/runs/51527213674) 均通过。两端各核对了 19 项新增单测，Linux 另通过 8 步 GUI 历史恢复验收。详见[双平台验证与主线整合](2026-12-21.md#双平台验证与主线整合)。

[2026-12-14 评审](2026-12-14.md)，已审上游断点为 `54f0b85805bb112c7b23693bd81753bc1897d731`。本期检查 44 个提交。Bash 追加提示符回调后丢失命令块、Windows 缺少 `unzip` 时无法解压 cargo-binstall ZIP 两项修复均已合入 main。本机验证和 [Linux 与 Windows 专项预检](https://github.com/Infinimesh-ai/InfiniShell-Desktop/actions/runs/49465073023) 均通过，已核对 `597c09c84` 的命令块断言、原生 PowerShell 解压记录及两端工件摘要。

[2026-12-07 评审](2026-12-07.md)，已审上游断点为 `46ce2b203bfefa4fb11b05abffcca2dc1d22f07f`。新增 26 个提交，选择性吸收 MCP/HTTP 安全依赖、终端密钥脱敏和三项测试稳定性修复。三组均已合入 main。[Linux 和 Windows 专项预检](https://github.com/Infinimesh-ai/InfiniShell-Desktop/actions/runs/48006410556)在候选 `376be0f1e` 全部通过，两平台各核对 26 项关键用例和 12 项双语用例的实际通过记录。

[2026-11-30 评审](2026-11-30.md) 检查 21 个提交，断点为 `3a09ce1a594023ae699deb2b7d2ea22968949cdf`，本期无新增高价值候选。遥测宏外冗余工作和 ACP 消息确认留作观察。

[2026-11-23 评审](2026-11-23.md)，已审上游断点为 `75f8808a1c94ee54840f517cfff54595589c32a5`。本期检查 57 个提交；MCP User-Agent、AWS JSON 与直接 ZIP 三项修复（实现 `e68496d3d`）已于 11 月 24 日合入并推送 main。本地 184 项回归、14 项 i18n、默认应用构建和官方 Windows ZIP 检查均通过；[Linux/Windows 专项验证](https://github.com/Infinimesh-ai/InfiniShell-Desktop/actions/runs/45547987804) 也已全部通过，两平台各 12 条新增回归均实际执行，工件摘要及测试 SHA 核验一致。主线产品源码与受验 `1175be105` 相同，后续仅续记文档，详见[整合记录](2026-11-23.md#2026-11-24-跨平台验证与主线整合)。任务分支与工作树已归档清理。下一轮从本期断点继续，这三项按已吸收处理。

上一期 [2026-11-16 评审](2026-11-16.md)，已审上游断点为 `3741d2b74728c9ba13520e7ba476ec193e3dd86c`。该期增量检查 45 个提交，待执行命令快照与日志轮转测试同步两项修复已于 11 月 17 日合入并推送 main。本地门禁与 [Linux/Windows 专项验证](https://github.com/Infinimesh-ai/InfiniShell-Desktop/actions/runs/44072448533) 全部通过；主线产品源码与已测版本一致，任务分支及工作树已归档清理，详见[主线整合记录](2026-11-16.md#2026-11-17-主线整合与任务清理)。这两项按已吸收处理，并继续核对当前 main 的等价实现。日期报告用于解释引入决策，不作为当前发布、候选或操作待办。

11 月 2 日三项修复已于 11 月 12 日与 PR #30 的输入提交、流式输出修复共同合入 main，整合后的本地与 Linux/Windows 定向预检均通过，两个已合并分支及工作树已归档清理；整合提交与验证边界见 [11 月 2 日报告的主线整合记录](2026-11-02.md#2026-11-12-主线整合)。[2026-10-26](2026-10-26.md) 的三项修复已吸收至 main，其本地及 Linux/Windows 验证边界仍以原报告为准。

[2026-10-19](2026-10-19.md) 的五组实现已在本轮起点 main 中核实；[2026-10-12](2026-10-12.md) 的续行快照与 TUI 补全隔离，以及 [2026-10-05](2026-10-05.md) 的选择性吸收也已有评审记录。不要仅因上游 patch-id 不同就重复推荐。Zap 专项评审不改变 Warp 上游扫描断点。

## 决策分类

| 状态 | 判据 |
| --- | --- |
| 已吸收 | 代码进入实际编译/运行路径，有明确本地提交及验证范围 |
| 部分吸收 | 只移植仍适用的路径，不恢复已裁剪的产品功能 |
| 本地等价 | 通过补丁或语义核对确认本地已有相同效果 |
| 继续观察 | 写明收益、冲突风险及重新评估条件 |
| 不适用 | 依赖停用的私有后端、商业化或已删除路径 |
| 不吸收 | 与项目定位冲突，或收益不足以覆盖维护成本 |

## 每轮流程

1. 读取根 `AGENTS.md`，核对工作树、main、origin/main 和上次评审断点。
2. 获取上游更新并记录共同祖先、双向提交数；优先检查新增提交。
3. 对候选同时阅读补丁与当前本地实现，用 `git cherry`、patch-id 和语义检索排除重复。
4. 记录上游 commit/PR、价值、适用路径、风险、移植方式和必要验证；不以文件仍存在判断功能已启用。
5. 巡检默认只读。需要落地时，在用户授权范围从 main 创建独立 `codex/upstream-essence-YYYY-MM-DD` 分支。
6. 先做聚焦回归，再执行 `cargo check`；涉及 UI、本地化、终端或跨平台行为时补适用验证，明确未覆盖项。
7. 更新本页评审断点；推翻旧决策时在新报告中说明原因，不把旧验证结果移用于新源码。

```sh
git fetch upstream master
git rev-parse main origin/main upstream/master
git merge-base main upstream/master
git rev-list --left-right --count main...upstream/master
git cherry -v main upstream/master
```
