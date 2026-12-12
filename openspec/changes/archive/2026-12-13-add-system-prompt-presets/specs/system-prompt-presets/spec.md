## Purpose
管理员可以在设置中集中维护多套系统提示词，为每把 API Key 独立选择一套供 Claude Code 和 Codex 使用，并随时恢复客户端原本的系统提示词。

## ADDED Requirements

### Requirement: 管理共享预设
系统 SHALL 仅允许管理员从设置子页维护命名预设，并持久保存正文和选择。

#### Scenario: 保存与编辑
- **WHEN** 管理员保存两套预设并重启服务
- **THEN** 两套均可编辑，保存本身不会自动绑定；修改已绑定正文后，下一请求使用新内容

#### Scenario: 保护已有设置
- **WHEN** 非管理员访问、提交空白名称或正文、引用不存在的资源、删除在用预设或写盘失败
- **THEN** 分别按原鉴权规则拒绝、返回 400、404、409 或 500，不改变现有选择

### Requirement: 每把密钥独立选择
系统 SHALL 默认不改写，且仅对已绑定密钥的目标客户端生效。

#### Scenario: 选择和还原
- **WHEN** 管理员为 A 选择预设，B 保持默认
- **THEN** A 的 Claude Code 和 Codex 终端及可识别官方编辑器使用同一套，B 不变；A 恢复默认后不改写且不删除预设

#### Scenario: 客户端不匹配
- **WHEN** 已绑定密钥用于普通 SDK、浏览器、未知或缺少客户端标识的请求
- **THEN** 保留原行为，即使模型名或路由包含目标产品名称

### Requirement: 完全替换客户端指令
系统 SHALL 仅替换客户端系统指令，不移除对话、工具或代理协议控制，不在普通日志预览预设正文。

#### Scenario: 两条 Messages 入口
- **WHEN** 命中预设的请求发往 /v1/messages 或 /cc/v1/messages
- **THEN** 替换顶层和内联 system，无原文也注入一次；非法内联内容仍返回 400；普通入口无新增时限，CC 流式保留 300 秒时限

#### Scenario: 两条 OpenAI 入口
- **WHEN** 命中预设的 Chat Completions 或 Responses 请求包含 system、developer 或 instructions
- **THEN** 所有客户端系统指令均被替换，保留 additional_tools、工具结果和代理生成的压缩任务

#### Scenario: 用量和会话一致
- **WHEN** 仅被替换的原文变化，其他输入和预设不变
- **THEN** 两条 count_tokens 路由、转发和缓存记账使用相同的有效内容，原文不导致会话或缓存前缀漂移
- **AND** 切换正文允许首次缓存未命中，不覆盖显式会话 ID

#### Scenario: 严格识别
- **WHEN** 已绑定 Key 通过任一支持的协议请求
- **THEN** 按大小写精确匹配带非空版本的产品名，Claude Code 还须有 cli 或 claude-vscode 入口；SDK、Desktop、相似前缀和不明确标识不改写

#### Scenario: 特殊文本和旁路
- **WHEN** 预设含动态通知或 thinking 示例
- **THEN** 正文仍为稳定系统块，不分流到用户消息、不抑制代理控制、不在请求和漂移日志中预览
- **AND** 已拦截的建议请求优先原样返回；其余命中请求先校验内联 system，纯搜索仅按有效内容计数，不额外调用模型

### Requirement: 保护绑定生命周期
系统 SHALL 在请求内使用固定快照，删除密钥后释放其绑定占用。

#### Scenario: 存储异常和并发
- **WHEN** 存储文件缺失、损坏或管理员在请求期间编辑
- **THEN** 缺失时允许新建，损坏时告警并禁止覆盖且不替换；编辑只影响后续请求
