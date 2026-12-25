# herdr-rail

Herdr 右侧翻译栏插件（**只依赖 `herdr`，不依赖 Lightty**）。在普通 split pane 中写中文，译成英文并追加到当前聚焦 pane 的输入框（不自动发送），同时支持自动回译 AI 英文回复与 Claude `AskUserQuestion` 问题卡。

插件内置了去敏后的通用翻译后端 [bin/polyglot-translate](bin/polyglot-translate)（仅依赖 `curl`、`jq`、`perl`），无需额外安装外部翻译脚本。

## 一键安装（推荐：自动装好 `herdr` + 插件 + 快捷键）

**方式 A：在 Lightty 内一键安装（无需敲命令）**
- 打开 Lightty 顶部工具栏的 **「设置 / Settings」→「翻译栏」** 标签页，点一次 **「一键安装并保存」**，即可离线把内嵌插件释放到 WSL/远端 Linux 的 `~/.local/share/herdr-rail`、自动安装缺失的 `herdr`、写入 `Alt+E` 快捷键并安全保存 `0600` `.env`。
- **安装完成后彻底脱离 Lightty**：即使关闭或卸载 Lightty，直接在任意终端运行 `herdr` 按 `Alt+E` 仍可正常使用。

**方式 B：在任意 Linux / WSL2 终端一条命令安装**

```bash
curl -fsSL https://raw.githubusercontent.com/LiuChen19960902/lightty/main/plugins/herdr-rail/install.sh | bash
```

如果你已经 clone 了本仓库，可直接执行（默认拷贝安装到 `~/.local/share/herdr-rail`，删改源码仓不影响运行；插件开发调试时加 `--dev-link` 才会直链源码目录）：

```bash
bash plugins/herdr-rail/install.sh
```

一键脚本会自动完成（全流程幂等，不会覆盖已有配置）：
1. 检查依赖（`python3`、`curl`、`jq`、`perl`）。
2. 若本机未安装 `herdr`，自动通过官方脚本（`https://herdr.dev/install.sh`）安装。
3. 将插件安装到标准用户目录（`~/.local/share/herdr-rail` 或 `~/.config/herdr/plugins/`）并注册给 `herdr`（若已存在旧版会自动干净替换）。
4. 向 `~/.config/herdr/config.toml` 写入 `alt+e` 与 `prefix+e` 快捷键（已存在则跳过），并通知运行中的 `herdr` 重载配置。
5. 若 `~/.config/polyglot-llm/.env` 不存在，创建 `0600` 权限的配置模板（已有凭据绝不覆盖）。

> 也可以手动安装：`herdr plugin install LiuChen19960902/lightty/plugins/herdr-rail` 或 `herdr plugin link /path/to/lightty/plugins/herdr-rail`，并在 `~/.config/herdr/config.toml` 中将 `alt+e` / `prefix+e` 绑定到 `finecat.rail.toggle`。

## 翻译后端配置

内置后端 `bin/polyglot-translate` 支持 OpenAI 兼容 `/chat/completions` 与 Gemini 原生 `:generateContent` 接口。

在 `${XDG_CONFIG_HOME:-$HOME/.config}/polyglot-llm/.env`（建议 `chmod 600`）中配置 API 凭据和模型：

```bash
TRANSLATE_BASE_URL="https://api.finecat.life"
TRANSLATE_API_KEY="your-api-key"
TRANSLATE_MODEL="your-primary-model"
# 可选：逗号分隔的回退模型列表
TRANSLATE_MODEL_FALLBACKS="fallback-model-1,fallback-model-2"
```

- `TRANSLATE_BASE_URL` 默认值为 `https://api.finecat.life`（无路径根地址会自动补全 `/v1/chat/completions`；FineCat 站点目前未开放自助注册，如需开通 FineCat 站点使用权限可联系 **`1779596108`**，也可直接替换为其他 OpenAI 兼容或 Gemini 接口）。
- 显式传入的环境变量优先级高于 `.env` 文件。
- **英文提示词人设**：英文目标默认使用洛杉矶 K–12 教师人设（保留 Markdown 格式、技术细节与课堂自然口语）；如需替换为自定义英文人设，可写入 `${XDG_CONFIG_HOME:-$HOME/.config}/polyglot-llm/persona-en.txt` 或设置 `POLYGLOT_EN_PERSONA_FILE=/path/to/persona.txt`（仅作用于英文目标，不影响英译中与 `gloss` 模式；设 `POLYGLOT_EN_PERSONA_FILE=""` 可禁用默认覆盖文件）。
- **思考强度与超时**：默认不发送 `reasoning_effort`（兼容 OpenAI `gpt-4.1-mini` / `gpt-4o` 等非推理模型）；如所用推理模型需要压低思考 token，可在 `.env` 中显式设置 `POLYGLOT_REASONING_EFFORT=none` 或 `low`。单次请求 `TRANSLATE_TIMEOUT`、回退链预算 `TRANSLATE_DEADLINE` 和 rail 整体超时 `RAIL_TRANSLATE_TIMEOUT` 默认均为 180 秒。
- **Gemini 原生接口**：当模型名以 `gemini` 开头时自动走 `/v1beta/models/<model>:generateContent` 并使用 `x-goog-api-key` 认证头（同时过滤 `thought: true` 思考片段）。

## 用法

- `alt+e` / `prefix+e`：在当前 tab 的右侧开关 rail。
- 在 rail 中写中文：
  - `alt+enter` / `ctrl+d`：翻译并填入目标 pane（追加，不回车）。
  - 填入失败时再次按 `alt+enter`：重试填入已有译文，不重新请求翻译；修改草稿后再按会重新翻译。
  - `←→↑↓`：移动草稿光标；草稿为空或只有 1 行时，`↑`/`↓` 直接上下滚动翻译历史（每次 5 行，`RAIL_SCROLL_LINES` 可调）。`Home` / `End` 移到段落首尾，`Backspace` / `Delete` 删除光标前后字符。
  - `PgUp` / `PgDn`（含修饰键）：随时滚动翻译历史（每次 10 行，翻译进行中也可滚）；分隔线会显示上下剩余行数。
  - `ctrl+t`：目标 pane 有待答问题卡时优先重译问题卡；否则手动强制翻译最新 AI 回复（可重译）。手动与自动触发均在失败后自动重试 3 次（最多 4 轮）。
  - `ctrl+u`：清空草稿和未填入的译文，不清翻译历史。
  - `ctrl+l`：清空当前目标的翻译区显示，保留草稿（隐藏旧记录且不再作为上下文，不物理删除 `history.jsonl`）。
  - `Esc`：取消正在进行的草稿翻译，保留草稿。
  - `ctrl+q` / `ctrl+c`：关闭 rail，同时取消尚未完成的翻译。
- 翻译进行中时，结果区与草稿之间的分隔线会显示流光箭头：草稿译成英文送往目标输入框为绿色 `<<<<<<<<` 向左流，回译 AI 回复或问题卡为蓝色 `>>>>>>>>` 向右流；空闲恢复暗色分隔线。
- 目标跟随焦点切换；已启动的翻译始终填入启动时的目标 pane，草稿、光标位置、未填入译文与历史均按目标 pane 独立持久化。
- **AI 回复自动翻译**：目标为 `pi`、`claude`、`codex` 或 `agy`（Antigravity CLI）时，自动读取对应本地会话 JSONL 的最新正式回复；仅当回复含英文字母且不含中文汉字时自动译成中文，显示为 `AI › 原文` + `译 › 中文`。首次打开或切到新 pane 时记录已有回复为基线，只自动翻译之后的新回复；随时可用 `ctrl+t` 手动触发。
- **Claude 问题卡自动翻译**：只翻译 Claude `AskUserQuestion` 问答卡，**绝不翻译 Bash/命令权限确认卡，也不读取终端屏幕**。按 `tool_use_id` 去重，显示为 `问 › 原文` + `译 › 中文`，绝不写入输入框或模型上下文；`RAIL_AUTO_CARD=0` 可关闭自动触发。

## 多轮上下文

中译英使用两类按目标 pane 隔离的历史：

- `POLYGLOT_HISTORY`：最近 5 组成功填入目标 pane 的（中文草稿 → 英文译文），作为多轮 `user` / `assistant` 消息。
- `POLYGLOT_AGENT_CONTEXT`：最新一条已入历史的 AI **英文原文**（不发中文回译，过滤中英混合回复），放在 system prompt 的 `<agent_context>` 中仅作术语与指代参考，默认保留末尾 2000 字（`RAIL_AGENT_CONTEXT_CHARS=0` 关闭）。

## 文件与权限

- `install.sh`：一键安装脚本（检查依赖、自动安装 `herdr`、安装/链接插件、幂等写入快捷键与 `.env` 模板）。
- `bin/rail.py`：toggle 入口、TUI 界面、焦点订阅与多轮历史管理。
- `bin/polyglot-translate`：内置翻译后端（`curl` + `jq` + `perl`）。
- `$HERDR_PLUGIN_STATE_DIR/history.jsonl`：翻译历史（`0600`，默认 `~/.local/state/herdr-rail`）。
- `$HERDR_PLUGIN_STATE_DIR/tabs/<workspace>-<tab>.json`：每个 tab 的 rail pane id 与最后目标。
- `$HERDR_PLUGIN_STATE_DIR/drafts/<pane>.json`：按目标保存的草稿、光标位置与未填入译文（`0600`）。
- `$HERDR_PLUGIN_STATE_DIR/translate.log`：请求日志（`0600`，记录 `draft`/`ai`/`card`/`fill` 耗时与失败原因，不含原文与译文）。

## 环境变量

| 变量 | 默认 | 说明 |
| --- | --- | --- |
| `RAIL_TRANSLATE_BIN` | 内置 `bin/polyglot-translate` | 翻译命令（stdin 原文 / stdout 译文）；未设置时优先用插件内置脚本，再回退 `PATH` |
| `RAIL_LANGUAGE` | `EN-US` | 草稿翻译目标语言，传给 `POLYGLOT_TARGET_LANGUAGE` |
| `RAIL_HISTORY_ROUNDS` | `5` | 发给模型的前几轮（草稿 → 译文） |
| `RAIL_AGENT_CONTEXT_CHARS` | `2000` | 最新 AI 英文原文参考上下文的最大字数，设 `0` 关闭 |
| `RAIL_SHOW_ROUNDS` | `30` | 回显区最多显示几轮 |
| `RAIL_USER_COLOR` | `36` | 「你」那行的 ANSI 颜色：36 青 / 34 蓝 / 35 紫 / 33 黄 / 0 默认 |
| `RAIL_AUTO_REPLY` | `1` | AI 回复自动翻译开关（设 `0` 只保留 `ctrl+t` 手动） |
| `RAIL_AUTO_CARD` | `1` | Claude `AskUserQuestion` 问题卡自动翻译开关（设 `0` 只保留 `ctrl+t` 手动） |
| `RAIL_REPLY_POLL_SECONDS` | `3.0` | AI 回复周期检查间隔（秒） |
| `RAIL_TRANSLATE_TIMEOUT` | `180` | 单次翻译超时（秒） |
| `RAIL_POLL_SECONDS` | `2.0` | 焦点轮询兜底间隔（另有 `herdr.sock` 订阅） |
| `RAIL_WIDTH_RATIO` | `0.30` | 打开后将 rail 收窄到 tab 宽度的比例 |
| `RAIL_MAX_WIDTH` | `96` | rail 最大列宽 |
| `RAIL_SCROLL_LINES` | `5` | `↑`/`↓` 滚动历史行数 |
| `RAIL_DEBUG` | 空 | 设 `1` 将按键和动作写入 `debug.log` |
| `POLYGLOT_LLM_ENV` | `~/.config/polyglot-llm/.env` | 自定义 `.env` 配置文件路径 |
| `POLYGLOT_EN_PERSONA_FILE` | 可选 `~/.config/polyglot-llm/persona-en.txt` | 显式英文目标人设文件路径；设为空字符串 `""` 禁用默认文件 |
| `POLYGLOT_REASONING_EFFORT` | 未设置（不发送） | 可选，显式设置（如 `none` / `low`）时传给 OpenAI 兼容接口的 `reasoning_effort` |

## 测试

```bash
# 本地使用 uv 运行
PYTHONPATH=plugins/herdr-rail/tests uv run --python /usr/bin/python3 --with pytest pytest plugins/herdr-rail/tests -v

# 或使用标准库 unittest（与 GitHub Actions CI 一致，无需额外依赖）
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s plugins/herdr-rail/tests -v
```

测试全部使用本地回环 HTTP 服务、隔离临时目录和伪终端适配器，不访问真实模型服务，也不操作真实 Herdr 窗格。
