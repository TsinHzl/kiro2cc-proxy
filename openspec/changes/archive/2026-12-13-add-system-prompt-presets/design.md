## 上下文
两条 Messages 入口独立，OpenAI 翻译后复用普通入口。系统块还参与会话派生、history[0]、原始 JSON 断点记账和计数。

## 目标 / 非目标
同一 Key 共用一个选择，默认不改写。不修改密钥格式、用户端、账号调度、Kiro 帧或响应协议。

## 决策
- 预设与 Key ID 映射同存配置目录 system_prompt_presets.json，不复制密钥。以稳定 ID 引用，写锁串行校验后 atomic_write，再发布共享快照。不跨文件更新 Key。忽略已删除 Key 的引用并在下次写入清理。
- 管理端受保护的 /api/admin/system-prompt-presets 提供查询、新增、编辑、删除与单 Key 绑定；解绑传 null。引用有效 Key 时禁止删除预设。文件缺失视为空库，损坏告警并禁写，代理不替换。
- 仅按已认证 Key 和明确 UA 入口选择。Claude Code 匹配 claude-cli/、claude-code/ 的 cli 或 claude-vscode；Codex 匹配 codex_cli_rs/、codex-tui/、codex_vscode/。不改变原 thinking 判断。
- 每请求读取一次。保留建议拦截和原输入校验，先替换再派生会话；OpenAI 利用可信 is_compaction 保留压缩控制。计数和指纹使用有效内容；断点画像同步去掉旧系统块及其断点，保留其他 cache_control。
- 沿用更新日志子页导航、PageHead 和 useApiKeys。预设编辑与逐 Key 选择分开，显示名称和编号，不显示密钥原文。中英文提示完全替换的影响。

## 风险 / 权衡
客户端标识可伪造，不能用于鉴权。预设会送往上游，启用远程计数或完整请求转储也可能暴露正文；说明中提示不要保存秘密。相同正文保持系统前缀稳定，变更正文可能影响缓存和无显式 ID 的会话。
回退时逐 Key 恢复默认即可，无须迁移历史 Key 文件。
