BUNDLE     := Hukiime.app/Contents
SWIFT_SRC  := $(wildcard Sources/*.swift)
DYLIB_SRC  := ../target/release/libhukiime_macos.dylib
DYLIB_DST  := $(BUNDLE)/Frameworks/libhukiime_macos.dylib
MIN_OS     := 14.0
ICON_NAME  := dayi3

.PHONY: all rust swift icns bundle install uninstall clean test

all: bundle

rust:
	cd .. && source $$HOME/.cargo/env && cargo build --release -p hukiime-macos

# Convert icons/$(ICON_NAME).png → Resources/$(ICON_NAME).icns; skip if PNG missing
icns:
	@if [ ! -f ../icons/$(ICON_NAME).png ]; then \
		echo "no icons/$(ICON_NAME).png — using IMKit default icon"; \
		rm -f Resources/$(ICON_NAME).icns; \
	else \
		set -e; \
		ICONSET=Resources/$(ICON_NAME).iconset; \
		rm -rf $$ICONSET && mkdir -p $$ICONSET; \
		sips -z 16 16   ../icons/$(ICON_NAME).png --out $$ICONSET/icon_16x16.png; \
		sips -z 32 32   ../icons/$(ICON_NAME).png --out $$ICONSET/icon_16x16@2x.png; \
		sips -z 32 32   ../icons/$(ICON_NAME).png --out $$ICONSET/icon_32x32.png; \
		sips -z 64 64   ../icons/$(ICON_NAME).png --out $$ICONSET/icon_32x32@2x.png; \
		sips -z 128 128 ../icons/$(ICON_NAME).png --out $$ICONSET/icon_128x128.png; \
		sips -z 256 256 ../icons/$(ICON_NAME).png --out $$ICONSET/icon_128x128@2x.png; \
		sips -z 512 512 ../icons/$(ICON_NAME).png --out $$ICONSET/icon_512x512.png; \
		sips -z 512 512 ../icons/$(ICON_NAME).png --out $$ICONSET/icon_512x512@2x.png; \
		iconutil -c icns $$ICONSET -o Resources/$(ICON_NAME).icns; \
		rm -rf $$ICONSET; \
		echo "✓ generated Resources/$(ICON_NAME).icns"; \
	fi

swift: rust
	mkdir -p $(BUNDLE)/MacOS $(BUNDLE)/Frameworks $(BUNDLE)/Resources
	swiftc \
		-target arm64-apple-macos$(MIN_OS) \
		-framework InputMethodKit \
		-framework AppKit \
		-import-objc-header Bridging/hukiime-Bridging-Header.h \
		-L../target/release -lhukiime_macos \
		-Xlinker -rpath -Xlinker @executable_path/../Frameworks \
		$(SWIFT_SRC) \
		-o $(BUNDLE)/MacOS/Hukiime

bundle: swift icns
	# Fix the install name embedded in the binary (path varies by Cargo version/layout)
	install_name_tool -change \
		$$(otool -L $(BUNDLE)/MacOS/Hukiime | awk '/libhukiime_macos/{print $$1}') \
		@rpath/libhukiime_macos.dylib \
		$(BUNDLE)/MacOS/Hukiime
	# Fix dylib's own ID so it's self-consistent when placed in Frameworks/
	install_name_tool -id @rpath/libhukiime_macos.dylib $(DYLIB_SRC)
	cp $(DYLIB_SRC) $(DYLIB_DST)
	cp Resources/Info.plist $(BUNDLE)/
	# Icon: copy if present, and patch Info.plist to reference it
	@if [ -f Resources/$(ICON_NAME).icns ]; then \
		cp Resources/$(ICON_NAME).icns $(BUNDLE)/Resources/$(ICON_NAME).icns; \
		if ! /usr/libexec/PlistBuddy -c "Print CFBundleIconFile" $(BUNDLE)/Info.plist 2>/dev/null | grep -q $(ICON_NAME); then \
			/usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string $(ICON_NAME)" Resources/Info.plist 2>/dev/null || true; \
			cp Resources/Info.plist $(BUNDLE)/; \
		fi; \
		echo "✓ app icon: $(ICON_NAME).icns"; \
	else \
		echo "ℹ no custom icon — using IMKit default"; \
	fi
	printf 'APPL????' > $(BUNDLE)/PkgInfo
	codesign --force --sign - $(BUNDLE)/Frameworks/libhukiime_macos.dylib
	codesign --force --sign - --deep Hukiime.app

install: bundle
	cp -r Hukiime.app "$$HOME/Library/Input Methods/"
	@echo ""
	@echo "✓ Installed to ~/Library/Input Methods/Hukiime.app"
	@echo "  → Log out and back in, or run:"
	@echo "    killall -HUP cfprefsd"
	@echo "  → Then add 虎崎輸入法 in System Settings → Keyboard → Input Sources"

uninstall:
	rm -rf "$$HOME/Library/Input Methods/Hukiime.app"

clean:
	rm -rf Hukiime.app

# Unit tests for the Foundation-only sources (ImeOutput + CandidateLogic).
# Run on a Mac (needs the Xcode/Swift toolchain XCTest). The IMKit controller
# itself is not unit-testable headless, so it is not compiled here.
CORE_SRC := Sources/ImeOutput.swift Sources/CandidateLogic.swift
test:
	swiftc -o /tmp/opencode/hukiime-macos-tests \
		$(CORE_SRC) Tests/HukiimeTests.swift -framework XCTest && \
		/tmp/opencode/hukiime-macos-tests
