#!/bin/sh
# hukiime macOS 打包腳本 — 產出一個自包含的 Hukiime-pack.zip（app + 引擎資料 + install.sh）
# 用法：hukiime-pack [--no-build] [輸出目錄，預設 ~/Desktop]
#   --no-build  跳過 make，直接用現成的 macos/Hukiime.app
set -e

REPO="$(cd "$(dirname "$0")/.." && pwd)"
BUILD=1
OUT="$HOME/Desktop"
for arg in "$@"; do
    case "$arg" in
        --no-build) BUILD=0 ;;
        *) OUT="$arg" ;;
    esac
done

if [ "$BUILD" = 1 ]; then
    echo "▶ 重建 (make -C macos) ..."
    make -C "$REPO/macos"
fi

APP="$REPO/macos/Hukiime.app"
[ -d "$APP" ] || { echo "✗ 找不到 $APP — 先跑 make -C macos（或拿掉 --no-build）"; exit 1; }

DATA="$HOME/Library/Application Support/Hukiime"
[ -f "$DATA/engines.toml" ] || { echo "✗ 找不到 $DATA/engines.toml（引擎資料）"; exit 1; }

STAGE="$OUT/Hukiime-pack"
rm -rf "$STAGE" "$OUT/Hukiime-pack.zip"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
cp -R "$DATA" "$STAGE/Hukiime"

cat > "$STAGE/install.sh" <<'INSTALL_EOF'
#!/bin/sh
# Hukiime 虎崎輸入法（大易三碼）安裝腳本 — Apple Silicon (arm64)
# 用法：解壓縮後，在此資料夾終端機執行 sh install.sh
set -e

SRC="$(cd "$(dirname "$0")" && pwd)"

# 1. 安裝 app 到 ~/Library/Input Methods/
mkdir -p "$HOME/Library/Input Methods"
rm -rf "$HOME/Library/Input Methods/Hukiime.app"
cp -R "$SRC/Hukiime.app" "$HOME/Library/Input Methods/"

# 2. 安裝引擎資料（大易三碼表）到 ~/Library/Application Support/Hukiime/
mkdir -p "$HOME/Library/Application Support"
rm -rf "$HOME/Library/Application Support/Hukiime"
cp -R "$SRC/Hukiime" "$HOME/Library/Application Support/Hukiime"

# 3. 清除下載隔離標記（AirDrop 通常沒有，瀏覽器下載會有）
xattr -dr com.apple.quarantine "$HOME/Library/Input Methods/Hukiime.app" 2>/dev/null || true

# 4. 在本機重新 ad-hoc 簽章（換機器後最保險）
codesign --force --sign - "$HOME/Library/Input Methods/Hukiime.app/Contents/Frameworks/libhukiime_macos.dylib"
codesign --force --deep --sign - "$HOME/Library/Input Methods/Hukiime.app"

# 5. 首次啟動（讓系統註冊輸入法）
open "$HOME/Library/Input Methods/Hukiime.app"

echo ""
echo "✅ 安裝完成。接著："
echo "   系統設定 → 鍵盤 → 文字輸入 → 編輯… → ＋ → Chinese (Traditional)"
echo "   → 選「虎崎輸入法」→ 加入"
echo "   （macOS 15 會跳視窗請你核准新的輸入法，按核准即可）"
echo "   之後用 Ctrl+Space 或地球鍵切換。Shift tap 切 中/EN。"
INSTALL_EOF

cat > "$STAGE/README.txt" <<'README_EOF'
Hukiime 虎崎輸入法 — 大易三碼（Apple Silicon / macOS 14+）

安裝：解壓縮後在終端機執行
       sh <解壓路徑>/Hukiime-pack/install.sh
接著：系統設定 → 鍵盤 → 文字輸入 → 編輯… → ＋ → Chinese (Traditional)
      → 加入「虎崎輸入法」。（macOS 15 會要求核准第三方輸入法）
      列表沒有就 killall -HUP cfprefsd 或登出再登入。

使用：Ctrl+Space／地球鍵切換；預設英文，Shift tap 切中文。
      ' [ ] - \ " { } _ 選字、空白選第一个、= 延伸鍵。
      Menu bar 圖示點下去：切中/EN、換引擎、開設定。

換字表：新的 .cin/.toml 放進 ~/Library/Application Support/Hukiime/
        並改 engines.toml，重開 Hukiime 即生效。

授權：大易字表版權屬於原專案（gcin/大易計畫），只限自用。
README_EOF

chmod +x "$STAGE/install.sh"
(cd "$OUT" && zip -qr Hukiime-pack.zip Hukiime-pack)
rm -rf "$STAGE"
echo "✓ 打包完成：$OUT/Hukiime-pack.zip（$(du -h "$OUT/Hukiime-pack.zip" | cut -f1 | tr -d ' ')）"
echo "  → AirDrop 給對方，解壓後跑 sh Hukiime-pack/install.sh"
