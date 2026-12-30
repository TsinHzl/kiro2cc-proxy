// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 更新日志静态数据
//!
//! 与 `build_model_list()`（`src/anthropic/handlers.rs`）同模式：编译期硬编码，
//! 随代码发布同步维护。新增版本时在 `build_release_notes()` 顶部追加一条即可，
//! `is_latest` 由 `CURRENT_VERSION` 与条目 `version` 自动比对设定，无需手工修改。
//!
//! 只收录改动大、用户能直接感知的重点变更；样式微调、文案润色与内部诊断日志不列入。

/// 中英双语文案
#[derive(Debug, Clone)]
pub struct Bilingual {
    pub zh: String,
    pub en: String,
}

impl Bilingual {
    fn new(zh: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            zh: zh.into(),
            en: en.into(),
        }
    }
}

/// 更新日志分类分组（固定使用「新功能」「优化」「修复」三类）
#[derive(Debug, Clone)]
pub struct ReleaseNoteGroup {
    pub title: Bilingual,
    pub items: Vec<Bilingual>,
}

/// 单个版本的更新日志
#[derive(Debug, Clone)]
pub struct ReleaseNote {
    pub version: String,
    pub is_latest: bool,
    pub groups: Vec<ReleaseNoteGroup>,
}

fn feat_group(items: Vec<Bilingual>) -> ReleaseNoteGroup {
    ReleaseNoteGroup {
        title: Bilingual::new("新功能", "New Features"),
        items,
    }
}

fn improve_group(items: Vec<Bilingual>) -> ReleaseNoteGroup {
    ReleaseNoteGroup {
        title: Bilingual::new("优化", "Improvements"),
        items,
    }
}

fn fix_group(items: Vec<Bilingual>) -> ReleaseNoteGroup {
    ReleaseNoteGroup {
        title: Bilingual::new("修复", "Fixes"),
        items,
    }
}

/// 当前发布版本（来自 Cargo.toml 的 [package].version 字段），编译期常量
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 构建更新日志列表，固定按版本号从新到旧声明（不做运行时排序）
///
/// `is_latest` 由 `CURRENT_VERSION` 与条目 `version` 比对自动设定，
/// bump Cargo.toml 后无需手动改此标记。
pub fn build_release_notes() -> Vec<ReleaseNote> {
    let mut notes = vec![
        ReleaseNote {
            version: "3.6.19".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "管理端新增「图片生成」工作台：支持文生图与图生图、模型档位 / 比例 / 风格预设、提示词模板与历史任务，数据保存在配置目录 image_studio/",
                        "Admin UI adds an Image Generation studio with text-to-image and image-to-image, model tiers / aspect ratios / style presets, prompt templates and task history; data is stored under image_studio/ in the config directory",
                    ),
                    Bilingual::new(
                        "按 API Key 绑定隔离 Kiro 与 Codex 账号池：未绑定的 Key 仅走 Kiro，使用 Codex 需显式绑定，历史混绑 Key 需先保留一个池后才能恢复推理",
                        "Kiro and Codex account pools are isolated by API Key binding: unbound keys use Kiro only, Codex requires an explicit binding, and legacy mixed-binding keys must keep a single pool to resume inference",
                    ),
                    Bilingual::new(
                        "Kiro 账号支持批量启用和禁用（#89），跳过无需变更的账号并保留失败项供重试",
                        "Kiro accounts support bulk enable and disable (#89), skipping accounts already in the target state and keeping failed items for retry",
                    ),
                    Bilingual::new(
                        "使用日志页新增「昨日」时间段，并移除 14 天统计选项",
                        "The usage logs page adds a Yesterday range and removes the 14-day range",
                    ),
                ]),
                improve_group(vec![
                    Bilingual::new(
                        "Kiro 上游新增读空闲超时 upstreamReadTimeoutSecs（默认 300 秒，0 表示不限制），长时间静默的思考可调大避免被中断，修改后重启生效",
                        "Adds the upstreamReadTimeoutSecs Kiro read idle timeout (default 300s, 0 disables it) so long silent thinking can be kept alive by raising it; requires a restart",
                    ),
                    Bilingual::new(
                        "Codex 账号列表展示各账号今日已用周额度，账号管理与使用日志的今日请求数和 Token 统一按北京时间统计",
                        "The Codex account list shows each account's weekly quota used today, and today's request and token counts in account management and usage logs are aligned to Beijing time",
                    ),
                    Bilingual::new(
                        "图片生成默认模型改为 gpt-image-2.6-sunburst",
                        "The default image generation model is now gpt-image-2.6-sunburst",
                    ),
                ]),
                fix_group(vec![
                    Bilingual::new(
                        "非法工具参数不再替换为空对象：非流式返回 502，流式返回错误事件；工具结果中的 tool_reference 保留工具名",
                        "Invalid tool arguments are no longer replaced with an empty object: non-streaming requests return 502 and streams emit an error event; tool_reference in tool results keeps its tool name",
                    ),
                    Bilingual::new(
                        "修复刷新 Token 遇 429 被计入失败、网络发送失败未切换账号，以及同轮选号重复刷新被限流账号的问题",
                        "Fixed refresh 429 responses counting as failures, network send failures not switching accounts, and throttled accounts being refreshed again within the same selection round",
                    ),
                    Bilingual::new(
                        "加固图片生成的任务存储与隐私门控，隔离鉴权图片缓存，修复重复提交、隐藏参考图外发和轮询竞态问题",
                        "Hardened image generation job storage and privacy gating, isolated authenticated image caching, and fixed duplicate submission, hidden reference image forwarding and polling races",
                    ),
                    Bilingual::new(
                        "修复按模型分组的空值崩溃与排序、Codex 今日用量跨重置统计，以及 Kiro 批量启停跨会话执行和重复写入问题",
                        "Fixed null crashes and sorting in per-model grouping, Codex today usage across quota resets, and Kiro bulk enable/disable running across sessions or writing duplicates",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.18".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "账号导入支持配对选择 Kiro 凭证文件（IdC），导入错误置顶显示",
                        "Account import now supports selecting a paired set of Kiro credential files (IdC), with import errors pinned to the top",
                    ),
                    Bilingual::new(
                        "Codex 账号新增额度详情弹窗，展示 5 小时 / 7 天额度、重置时间、订阅状态、使用统计与支持模型",
                        "Codex accounts gain a quota details dialog showing 5-hour / 7-day quotas, reset times, subscription status, usage stats and supported models",
                    ),
                    Bilingual::new(
                        "管理端使用日志支持按 IP 筛选，联动用量统计、模型分组与 CSV 导出",
                        "Admin usage logs can now be filtered by IP, with usage stats, per-model grouping and CSV exports following the filter",
                    ),
                ]),
                improve_group(vec![
                    Bilingual::new(
                        "Kiro 账号页指标精简为五栏，剩余积分同时显示总额度",
                        "The Kiro accounts page metrics are condensed to five cards, with remaining credits shown alongside the total quota",
                    ),
                    Bilingual::new(
                        "Codex 使用详情默认选中今日，概览显示账号下次重置时间",
                        "The Codex usage dialog now defaults to today, and its overview shows the account's next reset time",
                    ),
                ]),
                fix_group(vec![
                    Bilingual::new(
                        "修复 Codex 今日用量在额度重置后重复累计或丢失重置前用量的问题",
                        "Fixed Codex today usage being double-counted or losing pre-reset usage after a quota reset",
                    ),
                    Bilingual::new(
                        "修复账号导入校验问题及使用日志按带端口 IP 筛选漏选的问题",
                        "Fixed account import validation issues and usage log filtering missing IPs with ports",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.17".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![Bilingual::new(
                    "设置页支持自定义 Kiro 客户端输入和缓存 Token 上报比例（0.0001–10，默认 1），兼容原直通开关，保存后对新请求生效",
                    "Set the input and cache token reporting scale for Kiro responses from 0.0001 to 10 (default 1). The legacy toggle is supported, and changes apply to new requests.",
                )]),
                improve_group(vec![Bilingual::new(
                    "按 Kiro 公布的模型上下文窗口设置本地输入计量上限和空响应判断阈值，不裁剪请求内容",
                    "Local input accounting and empty-response thresholds now follow Kiro's published model context windows without truncating requests.",
                )]),
                fix_group(vec![
                    Bilingual::new(
                        "修复 Anthropic 和 OpenAI 接口误报 200K 输入上限的问题，OpenAI 接口在确认输入超限时返回 context_length_exceeded（#86）",
                        "Fixed incorrect 200K input limits in Anthropic and OpenAI errors. OpenAI endpoints now report context_length_exceeded for confirmed input limit errors (#86).",
                    ),
                    Bilingual::new(
                        "修复流式缓存读写量超过输入总量，以及缩放后 5m 和 1h 缓存写入分项与总量不一致的问题",
                        "Fixed streaming cache reads and writes exceeding total input and ensured scaled 5m and 1h cache writes add up to the reported total.",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.16".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "Codex 代理支持 Claude Code WebSearch 搜索并回传来源，对话页正确展示搜索与 API 来源",
                        "The Codex proxy now supports WebSearch for Claude Code and returns search sources, and the playground displays search and API sources correctly",
                    ),
                    Bilingual::new(
                        "账号管理按来源拆分 Kiro / Codex 统计，新增 Codex 今日使用百分比；账号筛选移至表头，明细页支持模型筛选并联动导出",
                        "Account management separates Kiro and Codex statistics by source and adds today's usage percentage for Codex; account filters move to table headers, and detail pages support model filtering that also applies to exports",
                    ),
                    Bilingual::new(
                        "进入模型列表时自动选中账号管理当前选中的 Kiro 或 Codex 标签",
                        "Opening the model list now selects the same Kiro or Codex tab you chose in account management",
                    ),
                ]),
                fix_group(vec![
                    Bilingual::new(
                        "修复 Kiro / Codex 今日指标串源，以及账号用量筛选、导出与分页过滤口径不一致的问题",
                        "Fixed mixed Kiro and Codex today metrics and inconsistent filtering, export and pagination for account usage",
                    ),
                    Bilingual::new(
                        "修复使用日志的 IP 归属地在缺少城市时只显示国家的问题，现回退显示省份",
                        "Fixed usage log IP locations showing only the country when the city was missing; the province is now shown instead",
                    ),
                    Bilingual::new(
                        "提升 13 个浅色主题主按钮文字的对比度，满足 WCAG AA",
                        "Improved primary button text contrast in 13 light themes to meet WCAG AA",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.15".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "Codex 账号支持 JSON / TXT 文件批量导入导出，测试连接支持选择账号可用的模型",
                        "Codex accounts support bulk import/export via JSON/TXT files, and Test Connection now lets you choose from the account's available models",
                    ),
                    Bilingual::new(
                        "使用日志支持按模型筛选，联动指标卡、请求表、按模型分组与导出",
                        "Usage logs can be filtered by model, with metric cards, request table, per-model grouping and export following the filter",
                    ),
                    Bilingual::new(
                        "新增 opus 5.6 / sonnet 5.6 模型支持，费用与 5.5 一致",
                        "Adds support for the opus 5.6 / sonnet 5.6 models, priced the same as 5.5",
                    ),
                ]),
                fix_group(vec![Bilingual::new(
                    "修复使用日志按模型筛选时可能出现的死锁、5.6 模型别名定价不一致及 Codex gpt-reserve 费用估算缺失",
                    "Fixed a possible deadlock when filtering usage logs by model, inconsistent pricing for 5.6 model aliases, and missing Codex gpt-reserve cost estimation",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.6.14".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![
                Bilingual::new(
                    "账号管理新增「使用详情」用量弹窗：按账号查看请求与 Credits 概览、模型分布、按 API Key 分解及质量指标，支持 7/30/90 天与全部范围切换",
                    "Account management adds a Usage Detail dialog: per-account overviews of requests and Credits, model distribution, per-API-key breakdown and quality metrics, with 7/30/90-day and all-time ranges",
                ),
                Bilingual::new(
                    "账号「更多」菜单新增测试连接：流式展示回复内容、耗时、首字延迟与 credits，支持切换模型",
                    "The account More menu has a new Test Connection action: streams the reply with duration, time to first token and credits, and supports switching models",
                ),
                Bilingual::new(
                    "使用日志支持点击行查看请求详情弹窗：展示用量概要、按模型公开定价拆分的费用明细与请求信息",
                    "Usage logs can be clicked to open a request detail dialog showing the usage summary, cost breakdown by public model pricing and request info",
                ),
            ])],
        },
        ReleaseNote {
            version: "3.6.13".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "新增隐私脱敏：开启后在请求发往上游前，把密钥与个人信息（API Key、私钥、Token、邮箱、身份证、银行卡等）替换为占位符，响应中自动还原；redactSecrets / redactPersonal 默认关闭，可在设置页热切换",
                        "New privacy redaction: when enabled, secrets and personal data (API keys, private keys, tokens, emails, ID and bank card numbers) are replaced with placeholders before requests go upstream and restored in responses; redactSecrets / redactPersonal are off by default and can be toggled on the Settings page",
                    ),
                    Bilingual::new(
                        "对话页支持将 mermaid 代码块渲染为流程图",
                        "The playground page now renders mermaid code blocks as flowcharts",
                    ),
                    Bilingual::new(
                        "系统提示词预设模板扩充至 16 套并统一为五段结构，新增技术调研、数据分析、重构迁移、数据库、运维部署、代码解读 6 套场景模板",
                        "System prompt presets expand to 16 templates with a unified five-part structure, adding 6 scenario templates for technical research, data analysis, refactoring and migration, databases, operations and deployment, and code reading",
                    ),
                ]),
                improve_group(vec![Bilingual::new(
                    "macOS 构建脚本复用未变更的前端产物并启用增量编译，二次构建大幅加快",
                    "The macOS build script reuses unchanged frontend output and enables incremental compilation, making rebuilds much faster",
                )]),
                fix_group(vec![Bilingual::new(
                    "修复余额弹窗内层卡片泛白残留的问题",
                    "Fixed inner cards in the balance dialog remaining tinted white",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.6.12".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "API Key 列表展示今日和近 30 天的 Credits 用量",
                        "The API key list now shows today's and the last 30 days' Credits usage",
                    ),
                    Bilingual::new(
                        "账号管理页无账号时显示空态引导，随明暗主题切换，并可直接添加账号或导入 KAM",
                        "The account page shows an empty-state guide when no accounts exist, follows the light and dark theme, and links to adding an account or importing KAM",
                    ),
                    Bilingual::new(
                        "服务启动后自动下载并更新 IP 归属地库，管理端与用户端自动刷新当前页",
                        "The IP geolocation database now updates automatically after startup, and the admin and user panels refresh the current page",
                    ),
                ]),
                improve_group(vec![Bilingual::new(
                    "API Key 请求列分行显示输入和输出 Token，并统一用量统计时区为北京时间",
                    "The API key request column shows input and output tokens on separate lines, and usage statistics now use Beijing time",
                )]),
                fix_group(vec![
                    Bilingual::new(
                        "修复超过 64 字符的 MCP 工具名导致上游返回 400 的问题，超长名称缩短后发送并在响应中还原（#84）",
                        "Fixed upstream 400 errors caused by MCP tool names longer than 64 characters. Long names are now shortened for the upstream and restored in responses (#84)",
                    ),
                    Bilingual::new(
                        "修复关闭添加账号和 KAM 导入弹窗后键盘焦点丢失的问题",
                        "Fixed keyboard focus being lost after closing the add-account and KAM import dialogs",
                    ),
                    Bilingual::new(
                        "加固 IP 归属地库更新的缓存替换安全，双端短暂故障恢复后重新轮询",
                        "Hardened cache replacement for IP geolocation database updates, and resumed polling after brief dual-end failures recover",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.11".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "设置页新增「系统提示词」：可按 API Key 为 Claude Code 和 Codex 指定自定义系统提示词预设，内置 10 套中英文模板",
                        "Settings now has System Prompts: assign a custom system prompt preset per API key for Claude Code and Codex, with 10 built-in bilingual templates",
                    ),
                    Bilingual::new(
                        "API Key 行新增「使用密钥」弹窗，一键生成 Claude Code / Codex CLI / OpenCode 客户端配置",
                        "API key rows now have a Use Key dialog that generates ready-to-paste client configs for Claude Code, Codex CLI and OpenCode",
                    ),
                ]),
                improve_group(vec![
                    Bilingual::new(
                        "全仓审计：持久化原子写入与并发序列化、流式解析热路径提速、EventStream 解码与优雅停机加固",
                        "Full-repo audit: atomic persistence with serialized writes, faster streaming hot paths, hardened EventStream decoding and graceful shutdown",
                    ),
                    Bilingual::new(
                        "新建 API Key 自创建时刻立即计时，移除「待激活」状态",
                        "New API keys start counting down immediately from creation with the pending state removed",
                    ),
                ]),
                fix_group(vec![
                    Bilingual::new(
                        "修复管理员密码校验超时、改密竞态与 401 自动退登边界问题",
                        "Fixed admin password verification timeouts, change-password races and edge cases in automatic logout on 401",
                    ),
                    Bilingual::new(
                        "修复管理端账号健康状态误判、续期状态滞留与批量验活重复刷新",
                        "Fixed account health misjudgement, stale renewal states and duplicated batch liveness checks in the admin panel",
                    ),
                    Bilingual::new(
                        "修复系统提示词预设的错误脱敏、请求统计与绑定缓存问题",
                        "Fixed error redaction, request accounting and binding cache issues in system prompt presets",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.10".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "使用日志新增请求来源协议标识（Anthropic / OpenAI），表格与 CSV 导出同步展示",
                        "Usage logs now record the request protocol (Anthropic / OpenAI), shown in the table and CSV export",
                    ),
                    Bilingual::new(
                        "对话页标题栏新增刷新当前会话按钮",
                        "The chat page toolbar has a new button that reloads the current conversation",
                    ),
                ]),
                improve_group(vec![Bilingual::new(
                    "创建与编辑 API Key 弹窗统一视觉与交互，新增剩余倒计时、到期预览与额度进度",
                    "The API key create/edit dialog has a unified look and now shows remaining time, expiry preview and quota progress",
                )]),
                fix_group(vec![
                    Bilingual::new(
                        "修复侧边栏连续切换展开/折叠后偶发自动回跳的问题",
                        "Fixed sidebars occasionally flipping back on their own after rapidly toggling collapse/expand",
                    ),
                    Bilingual::new(
                        "修复主侧边栏折叠态下 logo 无法点击跳转 GitHub 的问题",
                        "Fixed the collapsed sidebar logo not opening the GitHub link when clicked",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.9".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![Bilingual::new(
                    "模型列表静态回退表补充 Claude Opus / Sonnet / Haiku 5.5 系列（含 thinking 版本）",
                    "The static fallback model list now includes the Claude Opus, Sonnet and Haiku 5.5 series, with thinking variants",
                )]),
                improve_group(vec![
                    Bilingual::new(
                        "导入 Entra ID（External IdP）账号时新增校验：clientId 须为 UUID；tokenEndpoint 与 issuerUrl 须同租户且属于 Microsoft 登录域名；scopes 须包含 offline_access 与 codewhisperer scope；profileArn 必填",
                        "Importing Entra ID (External IdP) accounts now validates the clientId (must be a UUID), same-tenant tokenEndpoint and issuerUrl on Microsoft login domains, scopes (must include offline_access and a codewhisperer scope), and a required profileArn",
                    ),
                    Bilingual::new(
                        "External IdP 账号刷新前校验 tokenEndpoint：非 loopback 地址须为默认 443 端口的 https，且不能是 IP 地址，也不能带用户信息、查询参数或 fragment（本机 loopback 联调除外）",
                        "External IdP accounts now validate tokenEndpoint before refresh: non-loopback URLs must use https on the default port 443, must not be IP addresses, and must not contain userinfo, a query or a fragment (loopback is still allowed for local testing)",
                    ),
                ]),
                fix_group(vec![
                    Bilingual::new(
                        "修复 External IdP 账号的用量、模型列表、Profile 与 MCP 请求未携带 TokenType 头，控制面返回 Invalid token 的问题",
                        "Fixed usage, model list, profile and MCP requests of External IdP accounts missing the TokenType header, which made the control plane return Invalid token",
                    ),
                    Bilingual::new(
                        "修复持有真实 profileArn 的 External IdP 企业账号被排除出 Opus 路由的问题",
                        "Fixed External IdP enterprise accounts with a real profileArn being excluded from Opus routing",
                    ),
                    Bilingual::new(
                        "修复 KAM 导入时 External IdP 公共客户端（无 clientSecret）被误判为 social、走错刷新链路的问题",
                        "Fixed KAM import treating External IdP public clients (no clientSecret) as social, which sent them down the wrong refresh path",
                    ),
                    Bilingual::new(
                        "修复智能路由伪模型 auto 被计入账号模型数、模型页汇总与余额弹窗支持模型数的问题",
                        "Fixed the auto smart-routing pseudo model being counted in account model counts, model page totals and the balance dialog's supported-model count",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.8".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "每账号 RPM 上限改为账号级设置，移入账号编辑弹窗",
                        "The per-account RPM limit is now an account-level setting, moved into the account edit dialog",
                    ),
                    Bilingual::new(
                        "支持显式会话标识（X-Session-Id / X-Conversation-Id），并将 OpenAI 推理强度透传到上游",
                        "Added explicit session identifiers (X-Session-Id / X-Conversation-Id) and pass OpenAI reasoning effort through to upstream",
                    ),
                    Bilingual::new(
                        "模型页新增模型定价列；对话页代码块支持按语言语法高亮",
                        "The models page now has a pricing column, and code blocks in the chat page support per-language syntax highlighting",
                    ),
                ]),
                fix_group(vec![
                    Bilingual::new(
                        "修复长会话中累积的 token 预算提示被重复注入当前消息，现只保留最新一条（#78）",
                        "Fixed accumulated token-budget reminders being injected repeatedly into the current message in long sessions; only the latest one is kept now (#78)",
                    ),
                    Bilingual::new(
                        "修复模型定价口径与缓存读取显示为 0 的问题",
                        "Fixed model pricing figures and cache-read tokens being displayed as 0",
                    ),
                    Bilingual::new(
                        "修复模型数徽标在缓存过期后整列消失，以及使用日志过滤条件残留的问题",
                        "Fixed the model-count badge column disappearing after cache expiry, and stale usage-log filters persisting",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.7".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "账号管理新增 Kiro OAuth 登录（Social / 设备码），重复账号按邮箱级去重",
                        "Account management now supports Kiro OAuth login (social / device code), with duplicate accounts deduplicated by email",
                    ),
                    Bilingual::new(
                        "新增账号导出功能，可输出格式化 KAM JSON",
                        "Added account export, producing formatted KAM JSON",
                    ),
                    Bilingual::new(
                        "账号表格新增「模型数」徽标，余额弹窗标题展示该账号支持的模型总数",
                        "The account table now shows a model-count badge, and the balance dialog title displays the total number of models supported by each account",
                    ),
                ]),
                improve_group(vec![Bilingual::new(
                    "账号页移除手动粘贴添加账号入口，统一改用登录按钮",
                    "The manual paste entry for adding accounts has been removed in favor of the login button",
                )]),
                fix_group(vec![Bilingual::new(
                    "修复玻璃主题下导出弹窗复选框选中态不可见",
                    "Fixed the export dialog checkboxes having an invisible selected state under the glass theme",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.6.6".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "对话页图片支持点击放大查看，可在会话内切换多图，并支持滚轮、点击缩放与拖拽平移",
                        "Images in the chat page can now be enlarged on click, with navigation across all images in the session plus wheel and click zoom and drag panning",
                    ),
                    Bilingual::new(
                        "对话页流式输出中显示「生成中」胶囊指示",
                        "The chat page now shows a Generating pill while streaming output is in progress",
                    ),
                    Bilingual::new(
                        "账号余额弹窗新增「支持模型」列表",
                        "The account balance dialog now lists the models supported by each account",
                    ),
                ]),
                fix_group(vec![
                    Bilingual::new(
                        "修复用量详情页整页滚动与底部大片空白的问题，改为仅日志区域内部滚动",
                        "Fixed the usage detail page scrolling as a whole and leaving a large blank area at the bottom; scrolling is now kept inside the log area",
                    ),
                    Bilingual::new(
                        "修复切回对话页时重复拉取会话并闪加载态的问题",
                        "Fixed re-fetching the session with a loading flash when switching back to the chat page",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.5".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 cliProtocol 形态下上游以 400 返回额度耗尽时账号不被禁用、不故障转移的问题（#76）",
                "Fixed accounts not being disabled or failed over when the upstream reports quota exhaustion as HTTP 400 in cliProtocol mode (#76)",
            )])],
        },
        ReleaseNote {
            version: "3.6.4".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![Bilingual::new(
                    "cliProtocol 改为设置页全局开关，默认开启",
                    "cliProtocol is now a global switch on the settings page, enabled by default",
                )]),
                improve_group(vec![Bilingual::new(
                    "复用控制面 HTTP Client，消除 h2 GoAway 断链；收敛 DEBUG 日志范围并拆分前端 chunk",
                    "Reused the control-plane HTTP client to eliminate h2 GoAway disconnects, narrowed DEBUG logging, and split frontend chunks",
                )]),
                fix_group(vec![
                    Bilingual::new(
                        "注册根路径 /，消除 HEAD / 探活 404",
                        "Registered the root path / to remove 404 on HEAD / health probes",
                    ),
                    Bilingual::new(
                        "Release 从 changelog_data 生成版本改动点，并加固解析器与发布校验",
                        "Release notes are now generated from changelog_data, with a hardened parser and publish checks",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.3".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复重试次数把已禁用账号算进账号池的问题：只启用 1 个账号时不再按 9 次重试",
                "Fixed retry budgeting counting disabled accounts in the pool: with a single enabled account, requests no longer retry up to 9 times",
            )])],
        },
        ReleaseNote {
            version: "3.6.2".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "使用日志与日期明细支持按 API Key 和账号过滤；账号管理页新增单 API Key 区间用量聚合接口",
                        "Added filtering by API Key and account across usage logs and daily details, plus a range usage summary endpoint for a single API Key",
                    ),
                    Bilingual::new(
                        "对话页新增会话标题编辑、会话置顶、长消息折叠与透明日期标签",
                        "The chat page now supports editing session titles, pinning sessions, collapsing long messages, and transparent date labels",
                    ),
                    Bilingual::new(
                        "对话页新增 KaTeX 渲染 LaTeX 公式",
                        "The chat page now renders LaTeX formulas with KaTeX",
                    ),
                ]),
                improve_group(vec![
                    Bilingual::new(
                        "使用日志按模型分组改为全量统计，移除本页统计；总 Credits 卡片脚注改为平均每次消费",
                        "Model grouping in usage logs now aggregates all data instead of the current page, and the Total Credits card footnote shows the average per request",
                    ),
                    Bilingual::new(
                        "前端构建仅输出 warn 级别日志并去掉产物文件清单",
                        "Frontend builds now only print warn-level logs and no longer list output files",
                    ),
                ]),
                fix_group(vec![
                    Bilingual::new(
                        "修复 thinking 请求反推缓存读取为 0 时未回落前缀估算的问题",
                        "Fixed thinking requests not falling back to prefix estimation when the reverse-derived cache read was zero",
                    ),
                    Bilingual::new(
                        "修复按模型分组面板缺少失败态、切换后不保留，以及刷新等待期间面板未重拉的问题",
                        "Fixed the model grouping panel missing its failure state, losing the selection after switching, and not refetching while a refresh was pending",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.1".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "支持 Claude Fable 5.2（#72）；Kiro 目前仅以 Preview 形式对 Enterprise 组织开放，能否使用取决于账号权限",
                        "Added Claude Fable 5.2 support (#72); Kiro currently offers it only as a Preview to Enterprise organizations, so availability depends on account access",
                    ),
                    Bilingual::new(
                        "支持 GPT 6.2 Astra（gpt-6.2-astra）模型映射与透传",
                        "Added GPT 6.2 Astra (gpt-6.2-astra) model mapping and passthrough",
                    ),
                    Bilingual::new(
                        "使用日志页新增下载 CSV 功能",
                        "Added CSV download to the usage log page",
                    ),
                    Bilingual::new(
                        "自定义时间范围改用统一风格的自定义日期选择器",
                        "The custom time range now uses a new date picker that matches the rest of the UI",
                    ),
                ]),
                improve_group(vec![Bilingual::new(
                    "账号管理页积分数值保留两位小数并裁掉末尾 0，列表面板撑满视口、滚动收敛在列表区域内；API Key 列表默认按序号升序排列",
                    "The account page shows credits with up to two decimals (trailing zeros trimmed), the list panel fills the viewport with scrolling kept inside the list, and the API Key list is sorted by serial number ascending by default",
                )]),
                fix_group(vec![
                    Bilingual::new(
                        "修复对话页点击历史会话后高亮与标题不立即切换，以及会话加载或恢复期间删除、404、回滚可能清空或覆盖已显示会话的问题",
                        "Fixed the chat page not switching highlight and title right after selecting a history session, and sessions being cleared or overwritten when a load or restore hit a deletion, a 404, or a rollback",
                    ),
                    Bilingual::new(
                        "修复新增模型未触发记录迁移、导致部分升级场景下 NEW 徽章不显示的问题",
                        "Fixed new models not triggering a record migration, which could hide the NEW badge in some upgrade scenarios",
                    ),
                ]),
            ],
        },
        ReleaseNote {
            version: "3.6.0".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "使用日志支持记录上游失败与客户端取消请求，管理端与用户端明细表新增「结果」列（管理端展示脱敏后的失败原因，用户端不暴露错误详情；失败与取消仅记入明细，不计入日汇总）",
                        "Usage logs now record upstream failures and client-aborted requests, adding a Result column in both admin and user tables (admin shows sanitized error details while user views omit them; failed and aborted requests are excluded from daily summaries)",
                    ),
                    Bilingual::new(
                        "账号管理表格消费额度列新增额度重置倒计时展示",
                        "The account table's Consumption column now shows a countdown to quota reset",
                    ),
                    Bilingual::new(
                        "全新极光渐变与磨砂玻璃视觉升级：主题设置新增「极光玻璃」开关（默认开启），并同步对齐用户端极光风格及新增用量指标栏与环形进度组件",
                        "Aurora gradient and frosted glass visual refresh: added an Aurora glass toggle in Theme Settings (on by default), and aligned the user UI with a new metrics bar and progress ring components",
                    ),
                ]),
                fix_group(vec![Bilingual::new(
                    "修复主题设置页与侧边栏明暗切换按钮状态不同步的问题",
                    "Fixed light/dark mode toggles in Theme Settings and the sidebar falling out of sync",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.5.9".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 Free 账号无法使用 Opus 的问题：当上游模型列表明确包含 Opus 时（如带活动赠送额度的 Free 账号）放行；列表不含、探测失败或过期时仍排除（#71）",
                "Fixed Free accounts being unable to use Opus: they are now allowed when the upstream model list explicitly includes Opus (e.g. Free accounts with promotional entitlements), and still excluded when the list lacks it or the probe fails or expires (#71)",
            )])],
        },
        ReleaseNote {
            version: "3.5.8".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "KAM 导入支持一次选择或拖拽多个 JSON 文件并合并导入",
                        "KAM import now accepts multiple JSON files at once (picker or drag-and-drop) and merges them",
                    ),
                    Bilingual::new(
                        "思考结束后折叠扩展到 Claude Desktop、local-agent 等 Plain 样式客户端；统计行只显示 token 数，不再显示耗时",
                        "Thinking auto-collapse now also works in Plain-style clients such as Claude Desktop and local-agent; the summary line shows only the token count, no longer the elapsed time",
                    ),
                ]),
                improve_group(vec![
                    Bilingual::new(
                        "主侧边栏与对话侧边栏的折叠状态改由服务端持久化，刷新后保持一致",
                        "Main and chat sidebar collapse states are now persisted server-side and survive page refreshes",
                    ),
                    Bilingual::new(
                        "账号列表完整展示邮箱地址，不再脱敏截断",
                        "The account list now shows full email addresses without masking or truncation",
                    ),
                ]),
                fix_group(vec![Bilingual::new(
                    "修复 API Key 名称去重口径不一致的问题，提交前统一规范化处理",
                    "Fixed inconsistent API-key name dedup: names are now normalized before submission",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.5.7".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![
                    Bilingual::new(
                        "思考过程自动折叠：思考结束后收起为原生可折叠 thinking 块，末尾显示耗时与 token 摘要（thinkingCollapse，默认开启）",
                        "Thinking is now auto-collapsed: once thinking ends it folds into a native collapsible thinking block ending with an elapsed-time and token summary (thinkingCollapse, on by default)",
                    ),
                    Bilingual::new(
                        "对话输入框支持直接粘贴截图作为图片附件",
                        "The chat input box now supports pasting screenshots directly as image attachments",
                    ),
                ]),
                improve_group(vec![
                    Bilingual::new(
                        "每条回复的 token 用量后追加显示本条消耗的 credits",
                        "Per-reply credits are now appended after the token usage on each reply",
                    ),
                    Bilingual::new(
                        "每个 Key/账号的用量明细保留上限提高到 10 万条",
                        "The usage-detail retention cap per key/account is raised to 100,000 records",
                    ),
                ]),
                fix_group(vec![Bilingual::new(
                    "修复切换会话时模型选择未恢复为该会话最近使用模型的问题",
                    "Fixed the model selector not restoring the last-used model of a conversation when switching sessions",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.5.5".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![
                Bilingual::new(
                    "修复统计数据随明细条数上限裁剪而倒退的问题（issue #67）：日报、账号汇总及 Key 累计费用改读不裁剪的按日汇总，升级后首次启动自动回填，升级前已裁剪的历史无法恢复",
                    "Fixed statistics shrinking when detail records were pruned (issue #67): daily reports, account totals and key cumulative cost now read a never-pruned daily aggregate, backfilled on first start after upgrade; history pruned before the upgrade cannot be recovered",
                ),
                Bilingual::new(
                    "修复会话页历史消息中 thinking 标签泄漏的问题",
                    "Fixed thinking tags leaking into chat page history messages",
                ),
            ])],
        },
        ReleaseNote {
            version: "3.5.4".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 OpenAI Responses 端点中孤立的 function_call_output 导致会话持续 400 的问题（issue #66）",
                "Fixed orphaned function_call_output items in the OpenAI Responses endpoint causing every later request in a session to fail with 400 (issue #66)",
            )])],
        },
        ReleaseNote {
            version: "3.5.3".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![
                Bilingual::new(
                    "对话页新增后端存储的历史会话，支持选择 API Key、模型与思考力度，并支持联网搜索与图片/文本附件",
                    "The chat page now keeps persistent sessions on the backend, with API key, model and thinking-effort selection, web search, and image / text-file attachments",
                ),
                Bilingual::new(
                    "新增账号保活后台任务",
                    "Added a background account keep-alive task",
                ),
            ])],
        },
        ReleaseNote {
            version: "3.5.2".to_string(),
            is_latest: false,
            groups: vec![improve_group(vec![Bilingual::new(
                "客户端 token 直通（clientTokenPassthrough）默认开启，返回给客户端的 usage 为真实值；如需按系数缩放展示，可在设置中关闭",
                "Client token passthrough (clientTokenPassthrough) is now on by default, so usage returned to clients carries real values; turn it off to restore scaled display",
            )])],
        },
        ReleaseNote {
            version: "3.5.1".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "支持 Claude Fable 5.1（#60）；该模型仅对 Enterprise 客户开放，能否使用取决于账号权限",
                "Added Claude Fable 5.1 support (#60); Kiro only offers it to Enterprise customers, so availability depends on account access",
            )])],
        },
        ReleaseNote {
            version: "3.5.0".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 Claude Code 反复出现「Resume directly」死循环的问题（#59）",
                "Fixed the endless Resume directly loop in Claude Code (#59)",
            )])],
        },
        ReleaseNote {
            version: "3.4.46".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "账号余额弹窗展示 Kiro 账号完整详情，包括配额分解、奖励明细、订阅信息、Token 到期与账号添加日期",
                "The account balance dialog now shows full Kiro account details, including quota breakdown, bonus details, subscription info, token expiry and the account added date",
            )])],
        },
        ReleaseNote {
            version: "3.4.45".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 Sonnet 5.5 等模型的缓存读取几乎恒为 0 的问题：缓存读取反推改用全部 Claude 模型的实测费率",
                "Fixed cache reads being almost always 0 on models such as Sonnet 5.5, by using measured rates for all Claude models in cache-read inference",
            )])],
        },
        ReleaseNote {
            version: "3.4.43".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "聊天回复末尾新增本轮与会话累计 credits 展示（showSessionCredits）",
                "Chat replies now end with turn and session credits (showSessionCredits)",
            )])],
        },
        ReleaseNote {
            version: "3.4.42".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "账号管理与使用日志页切回浏览器标签页时自动刷新数据",
                "The account manager and usage log pages now refresh data when the browser tab regains focus",
            )])],
        },
        ReleaseNote {
            version: "3.4.41".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![Bilingual::new(
                    "设置页的 Kiro 请求体落盘取证支持网页浏览与下载（单个或 ZIP 打包），容器部署无需 SSH 取回",
                    "The Kiro request-body dump setting can now browse and download dump files in the web UI, individually or as a ZIP, so containerised deployments need no SSH",
                )]),
                fix_group(vec![Bilingual::new(
                    "修复编辑账号时 Client Secret 被浏览器自动填充的管理密码覆盖的问题（#58）；已被覆盖的账号需重新填入真实的 clientSecret",
                    "Fixed the Client Secret being overwritten by an autofilled admin password when editing an account (#58); affected accounts must re-enter their real clientSecret",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.4.40".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![
                Bilingual::new(
                    "输出 Tokens 改用 tiktoken BPE 真值统计，与思考 Token 口径一致，修复总输出少于思考 Token 的矛盾",
                    "Output tokens are now counted with tiktoken BPE, matching the thinking token count, which fixes total output appearing smaller than thinking tokens",
                ),
                Bilingual::new(
                    "根据上游 credits 消耗反推缓存读取 Token 数，缓存读取首次可观测",
                    "Cache-read tokens are now inferred from upstream credit consumption, making cache reads observable for the first time",
                ),
            ])],
        },
        ReleaseNote {
            version: "3.4.39".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 Claude Code 长会话中任务提醒使上游前缀缓存整段失效、credits 偏高的问题",
                "Fixed the mid-session task reminder in long Claude Code sessions invalidating the whole upstream prefix cache and inflating credits",
            )])],
        },
        ReleaseNote {
            version: "3.4.38".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 Codex Desktop 通过 /v1/responses 接入时 MCP 工具与子代理工具全部不可用的问题（#57）",
                "Fixed MCP and sub-agent tools being unavailable when Codex Desktop connects via /v1/responses (#57)",
            )])],
        },
        ReleaseNote {
            version: "3.4.37".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 Claude Code 开启 advisor 后整个会话每次请求都返回 400 的问题（#56）",
                "Fixed HTTP 400 on every request once Claude Code enables advisor (#56)",
            )])],
        },
        ReleaseNote {
            version: "3.4.36".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 Claude Desktop Cowork 模式下思考内容出现 ESC 方块与 ANSI 转义乱码的问题（#54）",
                "Fixed ESC blocks and literal ANSI sequences appearing in thinking content in Claude Desktop Cowork mode (#54)",
            )])],
        },
        ReleaseNote {
            version: "3.4.35".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "账号余额弹窗新增今日、近 7 天、近 30 天的多时段用量统计",
                "The account balance dialog adds usage stats for today, the last 7 days and the last 30 days",
            )])],
        },
        ReleaseNote {
            version: "3.4.34".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![
                Bilingual::new(
                    "账号编辑弹窗重构：已有凭据改为只读锁定展示，无值字段仍可补录",
                    "Account edit dialog redesigned: existing credentials are shown read-only, while empty fields stay editable",
                ),
                Bilingual::new(
                    "使用日志与账号详情页新增总费用、总 Credits 与总 Token 统计",
                    "Usage log and account detail pages add total cost, total credits and total token stats",
                ),
            ])],
        },
        ReleaseNote {
            version: "3.4.33".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "admin-ui 新增「使用文档」页，内置快速接入、开发指南、接口参考与排障指南",
                "New Usage Docs page in admin-ui with quick start, development guide, API reference and troubleshooting",
            )])],
        },
        ReleaseNote {
            version: "3.4.32".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![Bilingual::new(
                    "设置页新增 DEBUG 日志开关（debugLogs），可热切换，无需重启",
                    "New debugLogs switch in Settings to toggle DEBUG logs at runtime without a restart",
                )]),
                fix_group(vec![Bilingual::new(
                    "修复 Claude Code Read 工具返回的图片被静默丢弃的问题（issue #52，感谢 @jayus71 的 PR #53）",
                    "Fixed images returned by Claude Code's Read tool being silently dropped (issue #52, thanks to @jayus71 for PR #53)",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.4.31".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "新增 promptCacheAccounting 开关，按 Anthropic cache_control 规则在本地模拟缓存记账，默认关闭",
                "New promptCacheAccounting switch simulates cache accounting locally following Anthropic cache_control rules; disabled by default",
            )])],
        },
        ReleaseNote {
            version: "3.4.30".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![Bilingual::new(
                    "请求明细页全面接入按模型分组的统计面板（账号详情、API Key 详情、使用日志、日明细）",
                    "Per-model grouped stats panel rolled out to all request-detail views (account detail, API key detail, usage log, daily detail)",
                )]),
                fix_group(vec![Bilingual::new(
                    "修复 local-agent 等入口的思考文本化静默失效的问题（v3.4.23 引入的回归，issue #48）",
                    "Fixed thinking-as-text being silently disabled for local-agent and other entrypoints (regression from v3.4.23, issue #48)",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.4.27".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![
                Bilingual::new(
                    "支持上游新增的 kimi-k3 模型",
                    "Supports the new upstream kimi-k3 model",
                ),
                Bilingual::new(
                    "请求日志新增深度思考 Token 统计",
                    "Usage log adds thinking token statistics",
                ),
            ])],
        },
        ReleaseNote {
            version: "3.4.26".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "admin-ui 新增主题设置页，提供 37 套色彩主题与明暗模式组合",
                "admin-ui adds a theme settings page with 37 color themes combined with light and dark modes",
            )])],
        },
        ReleaseNote {
            version: "3.4.25".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "混合账号池按账号实际支持的模型路由，不再把请求分发到不支持目标模型的账号（issue #49）",
                "Mixed account pools now route by each account's supported models, so requests are no longer sent to accounts that lack the target model (issue #49)",
            )])],
        },
        ReleaseNote {
            version: "3.4.24".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 Claude Desktop 开启 thinkingAsText 时思考内容出现 ANSI 乱码的问题（issue #48）",
                "Fixed ANSI garbage in thinking output on Claude Desktop when thinkingAsText is enabled (issue #48)",
            )])],
        },
        ReleaseNote {
            version: "3.4.22".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "支持企业版 IdC 账号（IAM Identity Center），自动发现真实 profileArn（issue #43）",
                "Supports enterprise IdC accounts (IAM Identity Center) with automatic discovery of the real profileArn (issue #43)",
            )])],
        },
        ReleaseNote {
            version: "3.4.21".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "分块写入行数上限可配置，默认由 150 行放宽到 300 行（writeChunkingMaxLines，issue #46）",
                "The chunked-write line limit is now configurable and raised from 150 to 300 lines by default (writeChunkingMaxLines, issue #46)",
            )])],
        },
        ReleaseNote {
            version: "3.4.20".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 effort 徽章与深度思考生效状态不一致的问题",
                "Fixed effort badges not matching the effective thinking state",
            )])],
        },
        ReleaseNote {
            version: "3.4.19".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 issue #47 残留的缓存前缀漂移：token 预算提醒不再使 history[0] 缓存 key 逐轮变化",
                "Fixed the residual cache prefix drift in issue #47: the token budget reminder no longer changes the history[0] cache key every turn",
            )])],
        },
        ReleaseNote {
            version: "3.4.18".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![Bilingual::new(
                    "账号级深度思考开关成为最终裁决：关闭则强制关，开启则对支持的模型强制开，故障转移后按实际账号重算",
                    "The account-level deep-thinking switch is now final: off forces thinking off, on forces it on for supported models, recalculated after failover",
                )]),
                fix_group(vec![Bilingual::new(
                    "修复 issue #47：CC 注入的动态系统块逐轮累积导致前缀缓存持续失效",
                    "Fixed issue #47: dynamic system blocks injected by CC accumulated every turn and kept invalidating the prefix cache",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.4.16".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "支持 claude-haiku-5.5 模型映射（1M 窗口，128K 最大输出）",
                "Adds claude-haiku-5.5 model mapping (1M context, 128K max output)",
            )])],
        },
        ReleaseNote {
            version: "3.4.15".to_string(),
            is_latest: false,
            groups: vec![improve_group(vec![Bilingual::new(
                "请求带 Write 工具时追加分块写入约束，减少大块工具参数生成期间上游流被重置的情况",
                "Requests with a Write tool get a chunked-writing instruction, reducing upstream stream resets caused by large tool arguments",
            )])],
        },
        ReleaseNote {
            version: "3.4.14".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "思考文本化的时长行追加思考 Token 统计",
                "The thinking-as-text duration line now includes the thinking token count",
            )])],
        },
        ReleaseNote {
            version: "3.4.13".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![
                Bilingual::new(
                    "余额弹窗重设计，新增账号身份、认证与区域、运行健康等信息卡片",
                    "The balance dialog is redesigned with identity, auth and region, and runtime health cards",
                ),
                Bilingual::new(
                    "账号级 thinking adaptive 开关默认开启",
                    "The per-account thinking adaptive switch now defaults to on",
                ),
            ])],
        },
        ReleaseNote {
            version: "3.4.12".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复思考文本化输出在客户端显示多余竖线的问题",
                "Fixed stray vertical bars shown by clients in thinking-as-text output",
            )])],
        },
        ReleaseNote {
            version: "3.4.11".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "「思考内容文本化展示」默认开启",
                "Show Thinking as Text is now on by default",
            )])],
        },
        ReleaseNote {
            version: "3.4.10".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复上游偶发回显 system-reminder 元提示并泄漏到客户端正文的问题",
                "Fixed occasional upstream echoes of system-reminder metadata leaking into client response bodies",
            )])],
        },
        ReleaseNote {
            version: "3.4.9".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "新增 thinkingAsText 思考内容文本化展示，设置页可热切换",
                "Adds thinkingAsText to render thinking content as text, hot-toggleable in settings",
            )])],
        },
        ReleaseNote {
            version: "3.4.8".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 v3.4.1 起客户端规则（CLAUDE.md / system-reminder）遵从性回退的问题",
                "Fixed the client rule compliance (CLAUDE.md / system-reminder) regression introduced in v3.4.1",
            )])],
        },
        ReleaseNote {
            version: "3.4.7".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "设置页新增 Suggestion Mode、客户端 token 直通，以及 maxRPM、端口、代理地址的热更新",
                "Settings page adds hot-toggles for Suggestion Mode and client token passthrough, plus maxRPM, port and proxy URL",
            )])],
        },
        ReleaseNote {
            version: "3.4.6".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![Bilingual::new(
                    "Claude 系模型支持注入 thinking 字段（enable-thinking-display），客户端可观测深度思考输出",
                    "Claude-family models can inject the thinking field (enable-thinking-display), making reasoning output visible to clients",
                )]),
                fix_group(vec![Bilingual::new(
                    "修复 API Key 请求次数超过 1 万次后统计封顶的问题",
                    "Fixed API key request counts capping at 10,000",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.3.2".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "新增账号级深度思考（thinking adaptive）注入开关，可按账号独立开关",
                "Adds a per-account thinking adaptive injection switch that can be toggled independently for each account",
            )])],
        },
        ReleaseNote {
            version: "3.3.1".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 BuilderId 账号无法查询额度、报 400 Invalid profileArn 的问题",
                "Fixed BuilderId accounts failing balance queries with 400 Invalid profileArn",
            )])],
        },
        ReleaseNote {
            version: "3.3.0".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复反代链路首包延迟明显高于 Kiro CLI 直连的问题",
                "Fixed first-byte latency through the proxy being significantly higher than direct Kiro CLI connections",
            )])],
        },
        ReleaseNote {
            version: "3.2.1".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "effort 参数改为仅透传，修复 claude-sonnet-5 / claude-opus-5 反代链路响应明显变慢的问题",
                "effort is now pass-through only, fixing much slower responses from claude-sonnet-5 / claude-opus-5 through the proxy",
            )])],
        },
        ReleaseNote {
            version: "3.2.0".to_string(),
            is_latest: false,
            groups: vec![
                feat_group(vec![Bilingual::new(
                    "WebSearch 工具桥接升级为 Kiro MCP 真实搜索闭环",
                    "WebSearch tool bridging upgraded to a real Kiro MCP search loop",
                )]),
                fix_group(vec![Bilingual::new(
                    "修复 4.5 代际模型（haiku-4-5 / sonnet-4-5 / opus-4-5）全量请求 400 / 502 的问题",
                    "Fixed widespread 400 / 502 failures for the 4.5 generation models (haiku-4-5 / sonnet-4-5 / opus-4-5)",
                )]),
            ],
        },
        ReleaseNote {
            version: "3.0.17".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "新增账号不再复用已删除账号的 ID，避免继承历史用量与限流记录",
                "New accounts no longer reuse IDs from deleted accounts, avoiding inherited usage and throttling records",
            )])],
        },
        ReleaseNote {
            version: "3.0.1".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "新增 OpenAI 兼容端点 /v1/chat/completions 与 /v1/responses，可用 Kiro 额度调用 GPT-5.6 系列模型",
                "Adds OpenAI-compatible endpoints /v1/chat/completions and /v1/responses to run GPT-5.6 models on Kiro credits",
            )])],
        },
        ReleaseNote {
            version: "2.10.2".to_string(),
            is_latest: false,
            groups: vec![improve_group(vec![Bilingual::new(
                "/cc/v1/messages 改为实时流式转发，首字延迟不再等待上游响应结束",
                "/cc/v1/messages now forwards the stream in real time, so time to first token no longer waits for the full upstream response",
            )])],
        },
        ReleaseNote {
            version: "2.10.0".to_string(),
            is_latest: false,
            groups: vec![improve_group(vec![Bilingual::new(
                "Admin 后台 12 个页面按新设计稿改版",
                "All 12 Admin console pages redesigned to the new visual spec",
            )])],
        },
        ReleaseNote {
            version: "2.9.5".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "Admin 后台侧边栏支持折叠/展开",
                "Admin console sidebar supports collapse and expand",
            )])],
        },
        ReleaseNote {
            version: "2.9.0".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "Admin 后台支持中英文切换",
                "Admin console supports switching between Chinese and English",
            )])],
        },
        ReleaseNote {
            version: "2.8.25".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "模型列表按模型家族分组排列",
                "Supported models list is grouped by model family",
            )])],
        },
        ReleaseNote {
            version: "2.8.24".to_string(),
            is_latest: false,
            groups: vec![improve_group(vec![Bilingual::new(
                "管理员登录密码字段由 adminApiKey 改名为 adminPsw",
                "Renamed the admin login password field from adminApiKey to adminPsw",
            )])],
        },
        ReleaseNote {
            version: "2.8.23".to_string(),
            is_latest: false,
            groups: vec![improve_group(vec![Bilingual::new(
                "移除主 API Key 全局兜底认证，收窄鉴权入口",
                "Removed the global fallback authentication via the master API key, narrowing the authentication surface",
            )])],
        },
        ReleaseNote {
            version: "2.8.22".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "模型页按提供方家族着色，并标记同家族内最低与最高费率的模型",
                "The models page is color-coded by provider family and flags the lowest and highest priced model in each family",
            )])],
        },
        ReleaseNote {
            version: "2.8.21".to_string(),
            is_latest: false,
            groups: vec![feat_group(vec![Bilingual::new(
                "每日统计页新增最近 14 天 credits 趋势图",
                "Daily stats page adds a 14-day credits trend chart",
            )])],
        },
        ReleaseNote {
            version: "2.8.20".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new(
                "修复 Docker 镜像缺少 ip2region 数据文件导致构建失败的问题",
                "Fixed a Docker build failure caused by the ip2region data file missing from the image",
            )])],
        },
    ];

    // is_latest 后处理：与 CURRENT_VERSION 匹配的条目标为最新，
    // 列表里找不到时全部置 false（避免历史版本继续被高亮）
    let matched = notes
        .iter()
        .filter(|n| n.version == CURRENT_VERSION)
        .count();
    if matched == 1 {
        for n in notes.iter_mut() {
            n.is_latest = n.version == CURRENT_VERSION;
        }
    } else {
        for n in notes.iter_mut() {
            n.is_latest = false;
        }
    }

    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exactly_one_latest_version() {
        let notes = build_release_notes();
        // 至多一条 is_latest=true（changelog 未列当前版本时全部 false）
        assert!(
            notes.iter().filter(|n| n.is_latest).count() <= 1,
            "is_latest=true 至多一条"
        );
        // 当前版本在 changelog 里时必须被标 latest
        if notes.iter().any(|n| n.version == CURRENT_VERSION) {
            assert!(
                notes
                    .iter()
                    .any(|n| n.version == CURRENT_VERSION && n.is_latest),
                "当前版本 {} 在 changelog 中时必须 is_latest=true",
                CURRENT_VERSION
            );
        }
    }

    #[test]
    fn test_version_format() {
        let notes = build_release_notes();
        for note in &notes {
            assert!(
                note.version.split('.').count() == 3
                    && note
                        .version
                        .split('.')
                        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())),
                "版本号格式非法: {}",
                note.version
            );
        }
    }

    #[test]
    fn test_bilingual_fields_non_empty() {
        let notes = build_release_notes();
        for note in &notes {
            for group in &note.groups {
                assert!(!group.title.zh.is_empty(), "分组标题 zh 不能为空");
                assert!(!group.title.en.is_empty(), "分组标题 en 不能为空");
                for item in &group.items {
                    assert!(!item.zh.is_empty(), "条目 zh 不能为空");
                    assert!(!item.en.is_empty(), "条目 en 不能为空");
                }
            }
        }
    }
}
