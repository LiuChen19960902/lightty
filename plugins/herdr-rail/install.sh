#!/usr/bin/env bash
# 一键安装 herdr 与 herdr-rail 右侧翻译栏插件（只依赖 herdr，不依赖 Lightty）。
# 用法：
#   curl -fsSL https://raw.githubusercontent.com/LiuChen19960902/lightty/main/plugins/herdr-rail/install.sh | bash
#   bash plugins/herdr-rail/install.sh [--github] [--ref <ref>] [--dev-link] [--no-keybindings]
set -euo pipefail

PLUGIN_ID="finecat.rail"
HERDR_RAIL_REPO="${HERDR_RAIL_REPO:-LiuChen19960902/lightty/plugins/herdr-rail}"
HERDR_INSTALL_CMD="${HERDR_INSTALL_CMD:-tmp=\"\$(mktemp)\" && trap 'rm -f \"\$tmp\"' EXIT && curl -fsSL https://herdr.dev/install.sh -o \"\$tmp\" && sh \"\$tmp\"}"

FORCE_GITHUB=0
DEV_LINK=0
GIT_REF=""
SETUP_KEYBINDINGS=1

usage() {
	cat <<'EOF'
Usage: install.sh [--github] [--ref <git-ref>] [--dev-link] [--no-keybindings]

Options:
  --github          Install plugin from GitHub even when run from a local checkout
  --ref <git-ref>   Pass --ref <git-ref> to `herdr plugin install`
  --dev-link        Link the local checkout directly instead of copying to ~/.local/share/herdr-rail
  --no-keybindings  Skip adding alt+e / prefix+e bindings to herdr config.toml
  -h, --help        Show this help
EOF
}

while (( $# > 0 )); do
	case "$1" in
		--github)
			FORCE_GITHUB=1
			shift
			;;
		--dev-link)
			DEV_LINK=1
			shift
			;;
		--ref)
			if (( $# < 2 )); then
				echo "install: --ref requires an argument" >&2
				exit 1
			fi
			GIT_REF="$2"
			shift 2
			;;
		--no-keybindings)
			SETUP_KEYBINDINGS=0
			shift
			;;
		-h|--help)
			usage
			exit 0
			;;
		*)
			echo "install: 未知参数：$1" >&2
			usage >&2
			exit 1
			;;
	esac
done

SCRIPT_SRC="${BASH_SOURCE[0]:-}"
SCRIPT_DIR=""
if [[ -n "$SCRIPT_SRC" && -f "$SCRIPT_SRC" ]]; then
	SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$SCRIPT_SRC")" && pwd)"
fi

# 提前校验安装模式组合，避免报错前误删已有插件注册
if (( DEV_LINK == 1 )); then
	if (( FORCE_GITHUB == 1 )); then
		echo "install: --dev-link 与 --github 不能同时使用。" >&2
		exit 1
	fi
	if [[ -z "$SCRIPT_DIR" || ! -f "$SCRIPT_DIR/herdr-plugin.toml" ]]; then
		echo "install: --dev-link 只能在本地 plugins/herdr-rail 目录内运行。" >&2
		exit 1
	fi
fi

# 1. 检查运行依赖
missing=()
for cmd in python3 curl jq perl; do
	if ! command -v "$cmd" >/dev/null 2>&1; then
		missing+=("$cmd")
	fi
done
if (( ${#missing[@]} > 0 )); then
	echo "install: 缺少必需命令：${missing[*]}" >&2
	echo "install: 请先安装依赖，例如：sudo apt-get update && sudo apt-get install -y ${missing[*]}" >&2
	exit 1
fi

# 2. 查找或安装 herdr
find_herdr() {
	if [[ -n "${HERDR_BIN_PATH:-}" && -x "${HERDR_BIN_PATH}" ]]; then
		printf '%s\n' "$HERDR_BIN_PATH"
		return 0
	fi
	if command -v herdr >/dev/null 2>&1; then
		command -v herdr
		return 0
	fi
	for candidate in "$HOME/.local/bin/herdr" "$HOME/.cargo/bin/herdr"; do
		if [[ -x "$candidate" ]]; then
			printf '%s\n' "$candidate"
			return 0
		fi
	done
	return 1
}

if ! HERDR_BIN="$(find_herdr)"; then
	echo "install: 未检测到 herdr，正在通过官方脚本安装..."
	if ! bash -o pipefail -c "$HERDR_INSTALL_CMD"; then
		echo "install: herdr 安装失败，请检查网络连接与上方错误输出。" >&2
		exit 1
	fi
	if ! HERDR_BIN="$(find_herdr)"; then
		echo "install: herdr 安装后仍未在 PATH 或 ~/.local/bin 中找到，请检查输出。" >&2
		exit 1
	fi
fi

echo "install: 使用 herdr：$HERDR_BIN ($("$HERDR_BIN" --version 2>/dev/null || echo unknown))"

# 3. 安装或链接 herdr-rail 插件（若已有旧版链接或安装，先干净替换）
existing_line="$("$HERDR_BIN" plugin list 2>/dev/null | grep -F -- "- ${PLUGIN_ID} " || true)"
if [[ -n "$existing_line" ]]; then
	if [[ "$existing_line" == *"[local:"* ]]; then
		"$HERDR_BIN" plugin unlink "$PLUGIN_ID"
	else
		"$HERDR_BIN" plugin uninstall "$PLUGIN_ID"
	fi
fi

XDG_DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
RAIL_INSTALL_DIR="${RAIL_INSTALL_DIR:-$XDG_DATA/herdr-rail}"

install_local_copy() {
	local src="$1" dst="$2"
	mkdir -p "$dst/bin"
	cp "$src/herdr-plugin.toml" "$dst/herdr-plugin.toml.tmp"
	chmod 644 "$dst/herdr-plugin.toml.tmp"
	mv "$dst/herdr-plugin.toml.tmp" "$dst/herdr-plugin.toml"
	for name in rail.py polyglot-translate; do
		cp "$src/bin/$name" "$dst/bin/$name.tmp"
		chmod 755 "$dst/bin/$name.tmp"
		mv "$dst/bin/$name.tmp" "$dst/bin/$name"
	done
}

if (( FORCE_GITHUB == 0 )) && [[ -n "$SCRIPT_DIR" && -f "$SCRIPT_DIR/herdr-plugin.toml" ]]; then
	if (( DEV_LINK == 1 )); then
		echo "install: 开发模式直接链接源码目录：$SCRIPT_DIR"
		"$HERDR_BIN" plugin link "$SCRIPT_DIR" --enabled
	else
		echo "install: 安装插件到标准用户目录：$RAIL_INSTALL_DIR"
		install_local_copy "$SCRIPT_DIR" "$RAIL_INSTALL_DIR"
		"$HERDR_BIN" plugin link "$RAIL_INSTALL_DIR" --enabled
	fi
else
	install_args=(plugin install "$HERDR_RAIL_REPO")
	if [[ -n "$GIT_REF" ]]; then
		install_args+=(--ref "$GIT_REF")
	fi
	install_args+=(-y)
	echo "install: 从 GitHub 安装插件：$HERDR_RAIL_REPO"
	"$HERDR_BIN" "${install_args[@]}"
fi

# 4. 幂等写入 alt+e / prefix+e 快捷键到 herdr config.toml
XDG_CFG="${XDG_CONFIG_HOME:-$HOME/.config}"
HERDR_CONFIG="${HERDR_CONFIG_PATH:-$XDG_CFG/herdr/config.toml}"
if (( SETUP_KEYBINDINGS == 1 )); then
	mkdir -p "$(dirname -- "$HERDR_CONFIG")"
	if [[ -f "$HERDR_CONFIG" ]] && grep -Fq "${PLUGIN_ID}.toggle" "$HERDR_CONFIG"; then
		echo "install: 快捷键已存在于 $HERDR_CONFIG，跳过重复写入。"
	else
		if [[ -s "$HERDR_CONFIG" ]]; then
			printf '\n' >> "$HERDR_CONFIG"
		fi
		cat >> "$HERDR_CONFIG" <<'EOF'
# rail：alt+e / prefix+e 开关右侧翻译栏，写中文译成英文并追加到当前 pane 输入框
[[keys.command]]
key = "alt+e"
type = "plugin_action"
command = "finecat.rail.toggle"
description = "rail: 开关右侧翻译栏"

[[keys.command]]
key = "prefix+e"
type = "plugin_action"
command = "finecat.rail.toggle"
description = "rail: 开关右侧翻译栏"
EOF
		echo "install: 已写入 alt+e 与 prefix+e 快捷键到 $HERDR_CONFIG"
	fi
	"$HERDR_BIN" server reload-config >/dev/null 2>&1 || true
fi

# 5. 生成翻译后端 .env 模板（若已有配置则绝不覆盖）
ENV_FILE="${POLYGLOT_LLM_ENV:-$XDG_CFG/polyglot-llm/.env}"
ENV_CREATED=0
if [[ ! -f "$ENV_FILE" ]]; then
	ENV_DIR="$(dirname -- "$ENV_FILE")"
	mkdir -p "$ENV_DIR"
	chmod 700 "$ENV_DIR"
	(
		umask 077
		cat > "$ENV_FILE" <<'EOF'
# herdr-rail 内置翻译后端配置（权限 0600）
# 填入你的 OpenAI 兼容或 Gemini API 凭据后即可使用 Alt+E 打开右侧翻译栏。
TRANSLATE_BASE_URL="https://api.example.com/v1"
TRANSLATE_API_KEY="your-api-key"
TRANSLATE_MODEL="your-model-name"
# 可选：逗号分隔的回退模型列表
# TRANSLATE_MODEL_FALLBACKS="fallback-model-1,fallback-model-2"
EOF
	)
	chmod 600 "$ENV_FILE"
	ENV_CREATED=1
fi

echo ""
echo "install: 完成！在 herdr 中按 Alt+E（或 prefix+E）即可开关右侧翻译栏。"
if ! command -v herdr >/dev/null 2>&1; then
	echo "install: 提示：请将 $(dirname -- "$HERDR_BIN") 加入 PATH 后运行 herdr。"
fi
if (( ENV_CREATED == 1 )); then
	echo "install: 请编辑 $ENV_FILE 填入 TRANSLATE_BASE_URL、TRANSLATE_API_KEY 与 TRANSLATE_MODEL。"
else
	echo "install: 已保留现有翻译配置：$ENV_FILE"
fi
