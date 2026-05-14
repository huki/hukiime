BUNDLE     := Hukiime.app/Contents
SWIFT_SRC  := $(wildcard Sources/*.swift)
DYLIB_SRC  := ../target/release/libhukiime_macos.dylib
DYLIB_DST  := $(BUNDLE)/Frameworks/libhukiime_macos.dylib
MIN_OS     := 14.0

.PHONY: all rust swift bundle install clean

all: bundle

rust:
	cd .. && source $$HOME/.cargo/env && cargo build --release -p hukiime-macos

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

bundle: swift
	# Fix the install name embedded in the binary (path varies by Cargo version/layout)
	install_name_tool -change \
		$$(otool -L $(BUNDLE)/MacOS/Hukiime | awk '/libhukiime_macos/{print $$1}') \
		@rpath/libhukiime_macos.dylib \
		$(BUNDLE)/MacOS/Hukiime
	# Fix dylib's own ID so it's self-consistent when placed in Frameworks/
	install_name_tool -id @rpath/libhukiime_macos.dylib $(DYLIB_SRC)
	cp $(DYLIB_SRC) $(DYLIB_DST)
	cp Resources/Info.plist $(BUNDLE)/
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
