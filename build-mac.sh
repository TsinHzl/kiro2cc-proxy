#!/bin/bash
# kiro2cc-proxy 一键构建脚本
# 依次构建 web-ui/admin-ui、web-ui/user-ui 前端，再编译 Rust 二进制

set -eo pipefail

NPM_REGISTRY="https://registry.npmmirror.com"

log() { echo "[$(date '+%H:%M:%S')] $*"; }

cd "$(dirname "$0")"

echo "=================================================="
echo "  kiro2cc-proxy 构建脚本"
echo "=================================================="

# 检测 npm
if ! command -v npm &>/dev/null; then
    echo "[!] 未找到 npm，请先安装 Node.js"
    echo "    brew install node"
    exit 1
fi

# 检测 cargo
if ! command -v cargo &>/dev/null; then
    echo "[!] 未找到 cargo，请先安装 Rust"
    echo "    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
    exit 1
fi

NPM_VERSION=$(npm --version)
mkdir -p target

# 按路径和内容校验，避免重写相同的 dist 让 Cargo 误判为过期。
ui_hash() {
    node - "$NPM_VERSION" "$@" <<'JS'
const fs = require('node:fs')
const { createHash } = require('node:crypto')
const [npm, ...paths] = process.argv.slice(2)
const hash = createHash('sha256')
const env = Object.keys(process.env).filter(k => k === 'NODE_ENV' || k.startsWith('VITE_')).sort()
hash.update(JSON.stringify([process.version, process.arch, npm, env.map(k => [k, process.env[k]])]))

function add(path) {
    if (fs.statSync(path).isDirectory()) {
        for (const file of fs.readdirSync(path).sort()) add(`${path}/${file}`)
        return
    }
    const data = fs.readFileSync(path)
    hash.update(JSON.stringify([path, data.length])).update(data)
}
for (const path of paths) if (fs.existsSync(path)) add(path)
console.log(hash.digest('hex'))
JS
}

build_ui() (
    cd "web-ui/$1"
    local cache="../../target/$1.build-sha256" saved=""
    local deps=(package.json package-lock.json node_modules/.package-lock.json)
    local packages inputs outputs
    if [[ -f "$cache" ]]; then saved=$(<"$cache"); fi

    packages=$(ui_hash "${deps[@]}")
    if [[ "$saved" != "$packages "* || ! -x node_modules/.bin/tsc || ! -x node_modules/.bin/vite ]]; then
        log "npm install 开始 (registry: $NPM_REGISTRY)"
        taskpolicy -c utility npm install --registry "$NPM_REGISTRY" --progress
        packages=$(ui_hash "${deps[@]}")
        saved=""
    fi

    inputs=$(ui_hash src public index.html tsconfig*.json *.config.* .env*)
    outputs=$(ui_hash dist)
    if [[ -s dist/index.html && "$saved" == "$packages $inputs $outputs" ]]; then
        log "web-ui/$1 无变化，复用 dist"
        exit 0
    fi

    log "npm run build 开始..."
    taskpolicy -c utility npm run build
    [[ -s dist/index.html ]] || { echo "[!] web-ui/$1 缺少 dist/index.html"; exit 1; }
    outputs=$(ui_hash dist)
    printf '%s %s %s\n' "$packages" "$inputs" "$outputs" > "$cache.$$"
    mv "$cache.$$" "$cache"
    log "web-ui/$1 构建完成 ✓"
)

echo ""
echo "[1/3] 构建 web-ui/admin-ui..."
build_ui admin-ui

echo ""
echo "[2/3] 构建 web-ui/user-ui..."
build_ui user-ui

echo ""
echo "[3/3] 编译 Rust 二进制..."
jobs=${CARGO_BUILD_JOBS:-4}
# 本地默认关闭跨依赖优化，避免仅更新嵌入页面也重复优化依赖；发布构建仍按 Cargo.toml。
lto=${CARGO_PROFILE_RELEASE_LTO:-off}
log "cargo build --release 开始（并发: ${jobs}，LTO: ${lto}，首次构建或切换 LTO 模式较慢）..."
CARGO_PROFILE_RELEASE_INCREMENTAL=true CARGO_PROFILE_RELEASE_LTO="$lto" \
    taskpolicy -c utility cargo build --release -j "$jobs"
log "编译完成 ✓"

echo ""
echo "=================================================="
echo "  构建成功！"
echo "  二进制位置: ./target/release/kiro2cc-proxy"
echo "  运行: ./run-local-service-mac.command"
echo "=================================================="
