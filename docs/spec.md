# Telehand Spec

## Problem Statement

我在一台机器上跑 AI agent（如 Claude Code），但要操作的代码和文件在另一台机器上（家里的电脑、内网服务器、NAT 后面的开发机）。目前没有一个轻量、可自托管的方式，让 agent 通过标准协议直接读写那台机器上的文件：要么得给 agent 开 SSH（权限过大、配置繁琐），要么得在目标机器上整套部署 agent。我想要的是：在目标机器上跑一个小程序，拿到一个 MCP 地址，填进 agent 就能用，并且写操作被限制在我指定的目录里。

## Solution

Telehand 由两个程序组成：

- **server**：部署在公网可达的机器上。管理员用它的 CLI 创建 key（UUID）。它对 agent 暴露 MCP 端点 `/mcp/<key>`，对 runner 暴露 WebSocket 接入点，本身只做转发，不碰文件。
- **runner**：部署在文件所在的机器上。用 key 向 server 注册后，屏幕上打印 agent 要连接的 MCP 地址。runner 主动连 server（因此可以在 NAT 后面），收到工具调用后在本地执行。

runner 上可以注册多个 **project**：每个 project 有一个必填的主文件夹，以及可选的额外文件夹。agent 通过 MCP 工具 `list_project` 查看 project，然后在 `read` / `write` / `edit` 等工具的 `project` 参数里指明要操作的 project。相对路径相对主文件夹解析；`read` 可读任意路径，`write` / `edit` 只能落在 project 的文件夹范围内。工具行为照搬社区验证过的 pi coding agent，让模型用起来顺手。

## User Stories

### 部署与 key 管理（管理员）

1. 作为管理员，我希望用一条命令启动 server 并指定监听地址和数据目录，以便在任何 Linux 机器上快速部署。
2. 作为管理员，我希望 server 只用一个端口同时提供 MCP 和 runner 接入，以便防火墙和反代配置最简单。
3. 作为管理员，我希望 server 不内置 TLS，以便我按自己的习惯用反代或其他方式处理 HTTPS。
4. 作为管理员，我希望用 `key create` 生成一个 UUID key 并可附带备注名，以便区分不同机器。
5. 作为管理员，我希望 key 是 UUID，以便不必担心被枚举猜中。
6. 作为管理员，我希望用 `key list` 看到所有 key 及其备注和创建时间，以便管理。
7. 作为管理员，我希望用 `key remove`（别名 `rm`）删除 key，以便在机器退役或 key 泄露时立即收回权限。
8. 作为管理员，我希望 server 运行中执行 key 命令也能立即生效，无需重启 server。
9. 作为管理员，我希望 server 未运行时也能执行 key 命令，以便提前准备好 key。
10. 作为管理员，我希望 server 运行中创建的 key 不会因为 server 自己的持久化而被覆盖丢失。
11. 作为管理员，我希望 server 正常退出（Ctrl-C / SIGTERM）时把所有未写盘的状态写入，以便重启后不丢失选择。
12. 作为管理员，我希望 server 的状态存在一个人类可读的 JSON 文件里，以便必要时手动检查。
13. 作为管理员，我希望直接运行 `telehand-server` 就能在交互式菜单里启动 server、创建 / 查看 / 删除 key（删除时从列表里选择而不必手打 key），以便不必记命令；子命令仍保留给脚本和 Docker 使用。

### runner 注册与运行（runner 主人）

14. 作为 runner 主人，我希望用 `register <server_url> <key>` 一次性保存连接信息，以便之后只需 `run`。
15. 作为 runner 主人，我希望 `register` 时立即连一次 server 校验 key，以便尽早发现填错。
16. 作为 runner 主人，我希望注册成功后屏幕打印 agent 要用的 MCP 地址，以便直接复制给 agent。
17. 作为 runner 主人，我希望 `run` 常驻并在连接成功后再次打印 MCP 地址，以便随时找到它。
18. 作为 runner 主人，我希望 runner 主动连 server，以便机器在 NAT/防火墙后也能用。
19. 作为 runner 主人，我希望网络断开后 runner 自动以指数退避重连，以便笔记本睡眠唤醒后无需手动干预。
20. 作为 runner 主人，我希望在另一台机器上用同一个 key 启动 runner 时，新的接管、旧的收到"已被替代"提示并退出，以便迁移机器时不需要先去关旧的。
21. 作为 runner 主人，我希望被替代的 runner 不再自动重连，以便两台机器不会互相踢来踢去。
22. 作为 runner 主人，我希望 key 被管理员删除后，runner 收到"key 已移除"提示并退出，而不是无限重连。
23. 作为 runner 主人，我希望用已删除的 key 启动 runner 时得到明确的拒绝原因。
24. 作为 runner 主人，我希望 runner 的配置存在本机一个文件里，以便备份和查看。

### project 管理（runner 主人）

25. 作为 runner 主人，我希望用 `project add <dir> [--name <name>]` 注册一个带主文件夹的 project（不传名称时用文件夹名），以便 agent 有明确的工作目录。
26. 作为 runner 主人，我希望 project 名称唯一（文件夹名撞名时报错并提示用 `--name` 改名），以便 agent 用名称选择时不产生歧义。
27. 作为 runner 主人，我希望用 `project folder add <name> <dir>` 给 project 添加额外文件夹，以便 agent 能写入主目录之外的指定位置（例如共享配置目录）；用 `project folder remove <name> <dir>`（别名 `rm`）移除额外文件夹（按列出的路径，或文件夹还在时的任意路径），文件夹本身保留在磁盘上。
28. 作为 runner 主人，我希望额外文件夹只扩大可写范围、不改变相对路径基准，以便行为可预测。
29. 作为 runner 主人，我希望用 `project list` 查看所有 project 及其文件夹。
30. 作为 runner 主人，我希望用 `project remove <name>`（别名 `rm`）删除 project，用 `project rename <name> <new_name>` 改名。
31. 作为 runner 主人，我希望直接运行 `telehand-runner` 就能在交互式菜单里完成注册、运行和 project 管理（选择已有 project 而不必手打名称，输入文件夹时可用 Tab 补全；一级菜单里可一键把当前文件夹添加为 project，名称默认取文件夹名、只在撞名时才要求输入），以便不必记命令；子命令仍保留给脚本使用。
32. 作为 runner 主人，我希望修改 project 配置后运行中的 `run` 立即生效、无需重启，以便 agent 马上能用上新的 project。
33. 作为 runner 主人，我希望 project 配置和访问权限判断都在 runner 本地完成，以便即使 server 被攻破，攻击者也无法写入我未授权的目录。

### project 指定（agent）

34. 作为 agent，我希望用 `list_project` 看到 runner 上所有 project 的名称、主文件夹、额外文件夹，以便确认工作目录和可写范围。
35. 作为 agent，我希望 `read` / `write` / `edit` / `bash` / `grep` / `find` 每次调用都用必填的 `project` 参数指明 project，以便每次调用作用于哪个 project 一目了然，不依赖任何服务端状态。
36. 作为 agent，我希望漏填 `project` 或指定一个 runner 上不存在的 project 时得到明确错误，并列出可用的 project。
37. （已删除：`select_project` / `current_project` 工具。）
38. 作为 agent，我希望 server 重启、runner 重连都不影响我的调用，因为 project 不是服务端记住的状态。
39. （已删除：未选择 project 时的提示，由 #36 取代。）
40. 作为在同一个文件夹（同一个 MCP 地址）里同时开多个 agent 进程、并行开发同一 runner 上不同 project 的用户，我希望各进程互不影响：每次调用自带 project，不存在"抢当前 project"。

### 文件操作（agent）

41. 作为 agent，我希望 `read` 接受相对路径（相对主文件夹）和绝对路径。
42. 作为 agent，我希望 `read` 可以读取 runner 上任意路径的文件，以便查看系统配置、依赖源码等参考资料。
43. 作为 agent，我希望 `read` 支持 1 起始的 `offset` 和 `limit`，以便分段读取大文件。
44. 作为 agent，我希望 `read` 输出在 2000 行或 50KB（先到为准）处截断，并附带"用 offset=N 继续"的提示，以便不撑爆上下文又知道如何继续。
45. 作为 agent，我希望 `offset` 超出文件末尾时得到包含总行数的错误。
46. 作为 agent，我希望读取图片文件（jpg/png/gif/webp/bmp）时得到 MCP image 内容，且过大的图片被自动缩放，以便我能"看"图又不浪费上下文。
47. 作为 agent，我希望路径中的 `~`、前导 `@`、`file://` 前缀、Unicode 空格变体被自动规范化，以便我常见的路径写法都能用。
48. 作为 agent，我希望 `write` 在文件不存在时创建、存在时覆盖，并自动创建父目录。
49. 作为 agent，我希望 `write` 成功后得到简短的成功信息。
50. 作为 agent，我希望 `edit` 用一组 `{oldText, newText}` 在一次调用中完成多处替换，以便减少往返。
51. 作为 agent，我希望 `edit` 的每个 `oldText` 都对原文件匹配（而非逐步应用），并要求唯一、不重叠，以便结果确定。
52. 作为 agent，我希望 `oldText` 精确匹配失败时，`edit` 用模糊匹配（Unicode 规范化、忽略行尾空白、智能引号/破折号/特殊空格归一）再试一次，以便我复制文本时的细微差异不导致失败。
53. 作为 agent，我希望 `edit` 保留文件原有的换行风格（CRLF/LF）和 BOM，以便不产生无关 diff。
54. 作为 agent，我希望 `edit` 在找不到、多处匹配、重叠、空 `oldText`、替换后无变化时分别给出明确、可操作的错误信息。
55. 作为 agent，我希望 `edit` 宽容地接受旧式的顶层 `oldText`/`newText` 参数，或被序列化成字符串的 `edits`，以便不同模型的调用习惯都能成功。
56. 作为 agent，我希望 `write` / `edit` 的目标在 project 文件夹范围之外时被拒绝并说明原因。
57. 作为 runner 主人，我希望范围检查基于解析软链和 `..` 后的真实路径，以便 agent 无法借软链或相对路径逃逸。
58. 作为 runner 主人，我希望写入一个尚不存在的文件时，范围检查基于其最近已存在祖先目录的真实路径，以便新建文件同样受约束。
59. 作为 agent，我希望对同一文件的并发 `write` / `edit` 被依次执行，以便不会互相覆盖。

### 故障与可用性（agent）

60. 作为 agent，我希望 runner 离线时，任何工具（包括 project 相关工具）立即返回 "runner offline" 错误，以便我不会傻等。
61. 作为 agent，我希望 runner 离线时 MCP 端点本身仍能连接和列出工具，以便我的客户端配置不会因此报错。
62. 作为 agent，我希望使用无效或已删除的 key 访问 MCP 地址时得到 404。
63. 作为 agent，我希望工具调用在 runner 长时间无响应时超时并返回错误。

### 演进

64. 作为开发者，我希望以后加入 `bash` 工具时不需要修改 runner 与 server 之间的消息协议。
65. 作为 agent，我希望用 `bash` 在 `project` 参数所指 project 的主文件夹里执行命令（语义照搬 pi，输出截断除外：退出码 0 时输出不超过 30,000 字符则全部返回，否则只返回开头 2,000 字符；失败（非零退出码、超时、取消）时不超过 10,000 字符则全部返回，否则返回开头与末尾各 5,000 字符；截断时完整输出存入 runner 临时目录下的 `telehand/task-output/<9 位 CUID2>.output` 并给出路径，runner 启动时删除其中超过 3 天的文件；非零退出码为错误；可选超时，超时或取消时杀掉整个进程树）。
66. 作为 agent，我希望 `bash` 最多同步等待 `wait` 秒（默认且最大 50，超过按 50 处理）：命令在此之前结束则直接返回结果，否则命令继续在 runner 上运行并返回任务 ID 与最新输出；我用 `bash_result(task_id, wait)` 继续等待并取回结果（结果取回后任务即清除），用 `bash_kill(task_id)` 杀掉它。这样单次 MCP 调用总是很短，不受客户端请求超时限制。
67. 作为 runner 主人，我希望在 Windows 上 `bash` 依次使用 `TELEHAND_GIT_BASH_PATH`、`C:\Program Files\Git\bin\bash.exe`、PATH 中的 `bash.exe`；macOS/Linux 照 pi 使用 `/bin/bash`、PATH 中的 `bash`、最后 `sh`（`TELEHAND_GIT_BASH_PATH` 在所有平台优先）。

### MCP 代理（agent / runner 主人）

68. 作为 agent，我希望调用 runner 机器上 Claude Code 已配置的 MCP 服务器（user 作用域），以便使用只在那台机器上可用的 MCP（本地 stdio 服务器、内网 HTTP 服务器），而不必在我这边重新配置。
69. 作为 agent，我希望通过两个固定工具 `mcp_list`、`mcp_call` 使用它们，工具列表不随 runner 在线与否或配置变化而改变，以便只在启动时拉取一次工具列表的客户端（无状态 MCP 协议）也能用上之后才上线或新加的服务器。
70. 作为 agent，我希望 `mcp_list` 不带参数时只列出服务器名、transport 和状态（未启动 / 运行中 / 启动失败 / 不可用及原因），不启动任何服务器；带 `server` 时启动该服务器并列出其工具名、描述和完整输入 schema。
71. 作为 agent，我希望 `mcp_call(server, tool, arguments)` 返回工具的文字结果：文字原样返回、不截断；图片、音频、二进制资源等替换成一行占位文字（如 `[image omitted: image/png]`），文本资源展开成文字；没有文字时把 structuredContent 转成 JSON 文字；远端的 isError 原样透传。
72. 作为 agent，我希望服务器或工具不存在时得到明确错误并列出可用的服务器或工具；`arguments` 被序列化成字符串时也能被接受。
73. 作为 agent，我希望 stdio 服务器启动或握手失败时，错误里附带其 stderr 的最后 20 行。
74. 作为 runner 主人，我希望 Claude Code 里配置了什么就能用什么，无需在 telehand 中再配置；修改 Claude Code 的配置后无需重启 runner，配置变了的服务器被重启、删掉的被关闭，Claude Code 改写配置中无关的部分时不影响正在运行的服务器。
75. 作为 runner 主人，我希望服务器在第一次被用到时才启动，空闲 10 分钟后自动关闭，以便不用的 MCP 不占资源。

### Windows GUI（runner 主人）

76. 作为 Windows 上的 runner 主人，我希望有一个图形界面 `telehand-runner-gui.exe`（双击启动、不弹控制台），完整替代交互式菜单：注册 server、增删改 project 与额外文件夹、启动 / 停止 runner、查看并复制 MCP 地址，界面为中文。
77. 作为 runner 主人，我希望 GUI 与命令行共用同一个配置文件，任一边修改后另一边立即可见。
78. 作为 runner 主人，我希望 GUI 显示连接状态（未注册、已停止、连接中、已连接、重连中、被替代、key 被拒、出错）和最近 500 行日志，日志只在内存里。
79. 作为 runner 主人，我希望关闭窗口只是缩到托盘，托盘图标按状态变色（已连接绿、出错红、其他灰），左键单击显示窗口，右键菜单可显示窗口、启动 / 停止、退出。
80. 作为 runner 主人，我希望同一用户只运行一个 GUI，再次启动时唤出已在运行的那个的窗口。
81. 作为 runner 主人，我希望打开 GUI 时如已注册就自动连接 server。
82. 作为 runner 主人，我希望在 GUI 里开关开机自启：登录后不弹窗口，在托盘里自动连接。
83. 作为 runner 主人，我希望在 GUI 里手动检查更新：有新构建时显示其分支、提交、构建时间和提交信息，确认后一键下载、替换并重启到新版本，恢复更新前 runner 的运行状态；失败时还原。
84. 作为开发者，我希望每个 `dev/` 前缀分支构建成功后，产物自动发布到 GitHub 上一个固定的预发布 `auto-build`，GUI 从这里更新。

## Implementation Decisions

### 模块

- **协议模块**（runner ↔ server 共享）：定义 WebSocket 消息。握手消息携带 key 与 project 列表，之后 project 变更时 runner 发送新的 project 列表；请求消息为通用形态（请求 id、project 名、工具名、任意 JSON 参数），以便新增工具无需改协议；响应消息为 MCP 内容块列表或错误；另有心跳。专用 close code 至少包括"已被替代"与"key 已移除/无效"。
- **文件工具模块**（纯库，深模块）：对外接口仅为"给定 project 上下文（主文件夹、额外文件夹）与工具参数 → 返回内容块或错误"。内部封装路径规范化与解析、写范围检查、截断、read 的文本/图片处理与缩放、write、edit 的精确/模糊匹配、换行与 BOM 保留、同路径写串行化。所有 pi 行为（参数名、描述文案、截断提示、错误文案）集中在这里。
- **server**：key 存储、管理通道、runner 注册表、MCP 端点。
- **MCP 代理模块**（runner 使用的库，深模块）：对外接口为"Claude Code 配置路径 + 工具名（`mcp_list` / `mcp_call`）与参数 → 返回内容块或错误"。内部封装配置读取与变量展开、服务器的启动 / 连接 / 空闲关闭 / 重建、结果到文字的转换。MCP client 的依赖只进入这个模块。
- **runner**：本地配置与 CLI、连接管理（重连、被替代/被移除时退出）、请求分发到文件工具模块或 MCP 代理模块。
- 独立二进制（server、runner，以及 Windows 上的 runner GUI）放在同一个 Rust workspace 中，runner 不携带 server 的 HTTP/MCP 依赖。

### server 状态与 key

- 状态文件结构：以 key 为键，值包含备注名、创建时间。旧版本写入的当前 project 字段在加载时忽略。
- 状态文件只由运行中的 server 进程拥有：启动时读取一次；运行时变更先改内存，延迟 100ms 写盘（等待期间再有变更则重置计时），写入采用临时文件 + 原子重命名；收到退出信号时立即写盘。
- key 管理 CLI 通过数据目录下的 unix socket 管理通道请求运行中的 server 执行；连不上（server 未运行）时直接读写状态文件。
- 删除 key：立即从内存移除，向在线 runner 发送"key 已移除" close code；之后的 MCP 请求返回 404；用该 key 的握手同样被拒。

### 连接

- runner 主动建立 WebSocket；普通断线指数退避重连。
- 同一 key 新连接到来时踢掉旧连接（"已被替代" close code）；收到该 code 或"key 已移除" code 的 runner 打印提示并退出，不重连。
- server 在 runner 断线时清空该 key 缓存的 project 列表。
- runner 离线时所有 11 个 MCP 工具立即返回 "runner offline"。
- 工具调用超时约 60 秒；`bash` 与 `bash_result` 为 `wait` + 30 秒。
- server 放弃等待某个请求时（超时、agent 取消 MCP 请求）向 runner 发送取消消息；runner 取消该请求：`bash` 在同步等待期间被取消时杀掉进程树，`bash_result` 被取消只是停止等待。runner 断线不取消任何请求，命令继续运行，重连后可用 `bash_result` 取回结果；runner 重启则任务记录丢失。
- `bash_result` / `bash_kill` / `mcp_list` / `mcp_call` 不带 `project` 参数。

### MCP

- 使用官方 Rust MCP SDK 的 Streamable HTTP 服务端。SDK 不支持按路径区分租户，因此每个 key 懒创建一个独立的 MCP 服务实例，由一个按 key 分发的 HTTP 处理器转交；会话空间按 key 隔离。
- SDK 默认只允许 loopback Host，需要放开以支持远程访问。
- 暴露 11 个工具：`read`、`write`、`edit`、`bash`、`bash_result`、`bash_kill`、`grep`、`find`、`list_project`、`mcp_list`、`mcp_call`。不提供 ls。
- `grep` / `find` 照搬 pi，分别调用 runner 上的 ripgrep（`rg`）与 fd（`fd`；PATH 中没有 `fd` 而有 `fdfind` 时用后者，即 Debian/Ubuntu 的包名）；默认它们已在 PATH 中，不下载。
- server 不保存当前 project。`read` / `write` / `edit` / `bash` / `grep` / `find` 的输入 schema 由 server 在 pi 定义之上追加必填的 `project` 参数；server 校验该 project 在 runner 上报的列表中，然后把它从参数里取出，放进 WebSocket 请求的 project 字段转发（runner 与文件工具模块不变）。
- 原因：Claude Code 已改用无状态的 MCP 2026-07-28 协议（不发 `initialize`，没有 `Mcp-Session-Id`，SDK 对每个请求新建 handler），服务端无法区分同一地址的不同 agent 进程，任何按 key 或按会话记住的选择都会被共享或丢失。
- bash 后台任务（`bash_result` / `bash_kill`）按 runner 共享。

### project 与路径

- project 配置只存在于 runner 本地文件（同时保存 server 地址和 key）；runner 每次连接时上报 project 列表。runner 监视配置文件所在目录（文件以临时文件 rename 的方式替换），去抖后重新加载：project 变化时向 server 发送新列表，server 替换缓存；加载失败（如 JSON 写错）保留原配置并告警；server 地址和 key 的变更仍需重启生效。
- project = 唯一名称 + 必填主文件夹 + 0..n 额外文件夹。
- 相对路径相对主文件夹；绝对路径照收。`read` 不限范围；`write` / `edit` 的真实路径（解析软链与 `..`；不存在时取最近已存在祖先）必须位于某个 project 文件夹的真实路径之内。
- 工具语义以 pi coding agent（earendil-works/pi 的 coding-agent 工具实现）为准逐项照搬，包括 read 图片缩放规则。

### MCP 代理

- 配置来源：Claude Code 的 user 作用域，即 `$CLAUDE_CONFIG_DIR/.claude.json`（未设置时 `~/.claude.json`）顶层的 `mcpServers`。project / local 作用域、插件自带的 MCP、claude.ai 连接器不读。URL 等于本 runner 自己 MCP 地址的服务器被排除，避免自己调自己。
- 全部服务器对持 key 者可见，不设白名单（持 key 者本已可通过 `bash` 执行任意命令）。
- 配置按需重读：每次 `mcp_list` / `mcp_call` 时检查文件 mtime，变了才重新解析，然后逐个服务器对比配置：未变的保留（连接不断），变了的重建，删掉的关闭。不使用文件监视（Claude Code 运行时频繁重写该文件）。读取或解析失败时保留上次成功读到的服务器，并在下次调用时重试。
- transport：`stdio`；`http`（streamable HTTP，带配置里的静态 `headers`；未写 `type` 但有 `url` 时视为 `http`）。`sse` 等其他类型标记为不可用。需要 OAuth 的 HTTP 服务器（握手返回 401/403）报错说明不支持。
- 变量展开：`command`、`args`、`env`、`url`、`headers` 中的 `${VAR}` 与 `${VAR:-default}` 按 runner 进程环境展开（同 Claude Code）；缺少无默认值的变量时该服务器不可用并列出缺失的变量。
- stdio 服务器：cwd 为用户 home 目录；环境为 runner 进程环境加配置的 `env`；command 经 PATH（Windows 上含 PATHEXT）解析，因此 `npx` 能找到 `npx.cmd`；Windows 上不弹出控制台窗口。stderr 保留最后 20 行。
- 握手优先使用无状态协议（2026-07-28 的 `server/discover`），服务器不支持时回退到 `initialize`。
- 生命周期：第一次用到时启动 / 连接，之后所有 agent 共用同一实例，跨 runner 重连保留；空闲 10 分钟（无调用进行中）关闭；进程退出或连接断开后，下次调用时重建。
- 只代理 tools，不代理 resources / prompts。`mcp_call` 前确认工具存在（工具名列表按连接缓存，未命中时重新列出一次）。需要交互输入（input_required）或任务轮询的结果报错说明不支持。
- 超时沿用 60 秒工具超时；超时或 agent 取消时，runner 向该服务器发送 `notifications/cancelled`。
- 协议不变：`mcp_list` / `mcp_call` 走通用请求消息，project 字段为空。

### CLI

- server：在终端里不带子命令运行时进入交互式菜单（启动、创建 / 查看 / 删除 key；Esc 返回上一级，Ctrl-C 退出），菜单与子命令调用同一套逻辑；不在终端里时打印帮助。子命令：`serve`（监听地址、数据目录）、`key create [--name]`（别名 `new`、`add`）、`key list`、`key remove <key>`（别名 `rm`）。
- runner：在终端里不带子命令运行时进入交互式菜单（注册、运行、把当前文件夹添加为项目（当前文件夹已是某个项目的主文件夹时不显示）、项目管理；Esc 返回上一级，Ctrl-C 退出），菜单与子命令调用同一套逻辑；不在终端里时打印帮助。子命令：`register <server_url> <key>`、`run`、`project add <dir> [--name <name>]`、`project folder add <name> <dir>`、`project folder remove <name> <dir>`（别名 `rm`）、`project list`、`project rename <name> <new_name>`、`project remove <name>`（别名 `rm`）。
- MCP 地址由注册时的 server_url 拼接 `/mcp/<key>` 得到。

### Windows GUI

- 独立 crate `runner-gui`（二进制 `telehand-runner-gui`），只支持 Windows：用 Slint 做界面（含 Slint 自带的系统托盘 `SystemTrayIcon`），复用 runner 库运行连接；`windows_subsystem = "windows"`，不弹控制台。runner 库的 `run` 通过回调报告连接状态（连接中 / 已连接及 MCP 地址 / 几秒后重连），GUI 与 CLI 共用。
- 参数：`--minimized` 启动到托盘（开机自启用）；`--updated` 由更新流程传给新版本，新版本等旧进程退出后再启动；`--no-run` 启动时不连接。
- 单实例：命名事件 `Local\TelehandRunnerGui`；后启动的实例设置该事件后退出，先启动的实例收到后显示窗口。
- 开机自启：当前用户的 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `TelehandRunnerGui`，值为 `"<exe>" --minimized`；每次启动若已开启而路径不同（exe 被移动）则改写。
- 配置文件的变化（包括命令行的修改）每秒按修改时间检查一次，刷新 project 列表与注册状态。
- 图标只有一份 SVG（`assets/icon.svg`），构建时渲染出 exe 图标、窗口图标和三种状态的托盘图标。
- 更新：CI 构建时把 `GITHUB_SHA`、`GITHUB_REF_NAME` 编进 exe（本地构建没有，显示为开发版）。`dev/**` 分支在全部检查与构建通过后，把 `telehand-runner`（Linux）、`telehand-runner.exe`、`telehand-runner-gui.exe` 覆盖上传到预发布 `auto-build`（tag 移到该提交），最后上传 `build-info.json`（提交、分支、构建时间、提交信息、GUI exe 的 SHA-256）；多个分支同时构建时，最后完成的为准。GUI 只在用户点击时检查：`build-info.json` 的提交与自己不同即为有更新。更新只替换 GUI 自己：下载到 exe 旁的 `.exe.new` 并校验 SHA-256 → 停止 runner → 正在运行的 exe 改名为 `.exe.old`（Windows 允许）→ 新文件改名到原位 → 以 `--updated` 启动新版本（更新前 runner 未运行则加 `--no-run`）并退出；任一步失败则还原并恢复 runner。新版本启动后删除 `.exe.old`。

## Testing Decisions

- **好测试的标准**：只通过模块对外接口断言外部可观察行为（工具返回的内容/错误文本、文件系统最终状态、连接被关闭及 close code、HTTP 状态码），不断言内部数据结构、私有函数或调用顺序。重构内部实现时测试不应需要改动。
- **两层测试接缝**：
  1. **MCP 接缝（主）**：同一测试进程内启动 server（临时数据目录、随机端口）和 runner，用 MCP 客户端经 `/mcp/<key>` 发起真实调用。测试客户端使用无状态的 MCP 2026-07-28 协议（与 Claude Code 一致）。覆盖：漏填或填错 `project` 时文件工具报错并列出可用 project；需要 project 的工具 schema 都有必填 `project`；相对/绝对路径 read；范围外 read 成功、范围外 write/edit 被拒、软链逃逸被拒；edit 多处替换与模糊匹配的端到端效果；读取 png 得到 image 内容；runner 断开后所有工具立即 "runner offline"；同 key 第二个 runner 接入后旧 runner 收到"已被替代"；`key rm` 后 runner 收到"已移除"且 MCP 返回 404；server 运行中经管理通道创建的 key 立即可用且不被延迟写覆盖；同一 MCP 地址的两个客户端交替操作不同 project 互不影响；MCP 代理（用测试专用的 stdio MCP 服务器二进制）：`mcp_list` 两级列出且不列 project 作用域与自身地址、`mcp_call` 的文字 / 占位 / structuredContent / isError、字符串形式的 arguments、未知服务器或工具的错误、配置无关改动不重启而配置变化重启、启动失败时附带 stderr。
  2. **文件工具模块接缝（补充）**：针对 pi 语义中组合数量大的细节，直接调用文件工具模块的公开接口：截断边界（行数/字节先到、单行超 50KB、limit 提前停止）、offset 越界、CRLF/BOM 保留、模糊匹配各类归一、唯一性/重叠/空文本/无变化错误文案、宽松参数解析、路径规范化、写范围判断（含软链、`..`、新文件祖先目录）。
- **Prior art**：仓库目前为空，无既有测试；以 pi 源码中的行为与错误文案作为期望值来源。
- **执行环境**：本地无 Rust 环境，所有测试在 GitHub Actions 上运行，push 到 `dev/` 前缀分支时触发（clippy、全部测试；不检查格式）。Windows GUI 只在 Windows 上编译：Linux 上的检查用 `--exclude telehand-runner-gui` 跳过它，Windows 构建 job 单独对它跑 clippy。GUI 没有自动化测试。

## Out of Scope

- ls 工具。
- 多用户、账号体系、权限分级。
- 内置 TLS / ACME。
- 一个 key 同时服务多个 runner、负载均衡或 runner 高可用。
- 同一 project 被多个 agent 同时修改时的冲突保护。
- 服务端记住"当前 project"（按 key 或按 MCP 会话）。
- server 地址和 key 的热加载（修改后需重启 runner）。
- runner 注册凭证与 agent 访问凭证分离（当前共用同一个 UUID key）。
- Windows 上的 server 管理通道（unix socket）。
- MCP 代理：Claude Code 的 project / local 作用域、插件 MCP 与 claude.ai 连接器；SSE transport；OAuth；resources / prompts；非文字内容（图片、音频、二进制资源只给占位文字）；输出截断；需要交互输入或任务轮询的工具结果。

## Further Notes

- **安全取舍**：MCP 地址中的 UUID 即全部凭证，泄露等同于给出该 runner 上任意文件的读权限与 project 范围内的写权限；同一 key 也可被用来冒充 runner。这是为简化使用而接受的风险，key 泄露时应立即 `key rm`。
- **读不受限**：`read` 可读取 runner 上该进程有权限读取的任何文件（包括密钥文件），应以低权限用户运行 runner。
- 参考实现：pi coding agent 的 read / write / edit / truncate / path 工具源码；官方 Rust MCP SDK 的 Streamable HTTP 服务端。
