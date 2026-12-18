# Builds SrcWranglr and packages it for the platform you run make on.
#
#   make              release binary (target/release/srcwranglr)
#   make package      this platform's package, in dist/:
#                       macOS    SrcWranglr.app and SrcWranglr-<version>-macos-<arch>.dmg
#                       Linux    srcwranglr-<version>-linux-<arch>.tar.gz
#                       Windows  srcwranglr-<version>-windows-<arch>.zip (Git Bash / MSYS2)
#   make app          macOS: just the .app bundle, with its icon
#   make install      macOS: copy the .app to $(APPLICATIONS)
#                     Linux: install binary, .desktop file and icons under $(PREFIX)
#   make uninstall    undo `make install`
#   make check        format check, clippy and tests
#   make icons        re-render assets/icon-*.png from assets/icon.svg (needs rsvg-convert)
#   make screenshots  re-draw the README screens from the app itself, on memcached,
#                     into target/screenshots/png, and rebuild the README slideshow
#                     (needs ImageMagick and libwebp)
#   make clean        remove dist/ and cargo's build output
#
# Variables: SIGN_IDENTITY (macOS codesign identity; default "-" = ad-hoc),
# BUNDLE_ID, APPLICATIONS (default /Applications), PREFIX (default /usr/local),
# DESTDIR (staging root for packagers).
#
# NOTICE: Large majority of this Makefile is LLM generated.

APP           := srcwranglr
# The name people see: the macOS app bundle and disk image.
APP_NAME      := SrcWranglr
VERSION       := $(shell sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n 1)
ARCH          := $(shell uname -m)
CARGO         ?= cargo
RELEASE       := target/release
BUNDLE_ID     ?= io.github.jdefrancesco.srcwranglr
SIGN_IDENTITY ?= -
APPLICATIONS  ?= /Applications
PREFIX        ?= /usr/local
ICON_SVG      := assets/icon.svg
ICON_1024     := assets/icon-1024.png
ICON_256      := assets/icon-256.png
# The bundled fonts' licenses (SIL OFL), which ship with the binary.
FONT_LICENSES := assets/fonts/LICENSE-SourceCodePro.md assets/fonts/LICENSE-Iosevka.md
# The project the README screenshots show, at a pinned release so they don't drift.
SCREENSHOT_REPO := https://github.com/memcached/memcached
SCREENSHOT_TAG  := 1.6.47
# In a folder named for the project, since the app shows the folder name.
SCREENSHOT_SRC  := target/screenshots/$(SCREENSHOT_TAG)/memcached
# The full-size PNGs stay out of git; only the slideshow built from them is kept.
SCREENSHOT_PNG  := target/screenshots/png

ifeq ($(OS),Windows_NT)
  PLATFORM := windows
else
  UNAME := $(shell uname -s)
  ifeq ($(UNAME),Darwin)
    PLATFORM := macos
  else ifeq ($(UNAME),Linux)
    PLATFORM := linux
  else
    PLATFORM := unsupported
  endif
endif

# Everything built here lands in dist/ (deleted only by name below).
APP_BUNDLE    := dist/$(APP_NAME).app
ICONSET       := dist/$(APP).iconset
ICNS          := dist/$(APP).icns
DMG           := dist/$(APP_NAME)-$(VERSION)-macos-$(ARCH).dmg
DMG_STAGING   := dist/dmg-staging
LINUX_NAME    := $(APP)-$(VERSION)-linux-$(ARCH)
WINDOWS_NAME  := $(APP)-$(VERSION)-windows-$(ARCH)

.PHONY: all build test check package package-macos package-linux package-windows \
	package-unsupported app dmg install install-macos install-linux uninstall \
	uninstall-macos uninstall-linux icons screenshots clean

all: build

build:
	$(CARGO) build --release --locked

test:
	$(CARGO) test --locked

check:
	$(CARGO) fmt --check
	$(CARGO) clippy --all-targets --locked -- -D warnings
	$(CARGO) test --locked

package: package-$(PLATFORM)

package-unsupported:
	@echo "No package format for $(UNAME); 'make build' gives you $(RELEASE)/$(APP)." >&2
	@exit 1

# macOS 

package-macos: dmg

app: build $(ICNS)
	rm -rf "dist/$(APP_NAME).app"
	mkdir -p "$(APP_BUNDLE)/Contents/MacOS" "$(APP_BUNDLE)/Contents/Resources"
	cp "$(RELEASE)/$(APP)" "$(APP_BUNDLE)/Contents/MacOS/$(APP)"
	cp "$(ICNS)" "$(APP_BUNDLE)/Contents/Resources/$(APP).icns"
	cp $(FONT_LICENSES) "$(APP_BUNDLE)/Contents/Resources/"
	sed -e 's/@VERSION@/$(VERSION)/g' -e 's/@BUNDLE_ID@/$(BUNDLE_ID)/g' \
		packaging/macos/Info.plist > "$(APP_BUNDLE)/Contents/Info.plist"
	plutil -lint "$(APP_BUNDLE)/Contents/Info.plist"
	codesign --force --sign "$(SIGN_IDENTITY)" "$(APP_BUNDLE)"
	@echo "Built $(APP_BUNDLE)"

# Every size macOS asks an .icns for, scaled down from the 1024px master.
$(ICNS): $(ICON_1024)
	rm -rf "dist/$(APP).iconset"
	mkdir -p "$(ICONSET)"
	for size in 16 32 128 256 512; do \
		sips -z $$size $$size "$<" --out "$(ICONSET)/icon_$${size}x$${size}.png" >/dev/null && \
		sips -z $$((size * 2)) $$((size * 2)) "$<" \
			--out "$(ICONSET)/icon_$${size}x$${size}@2x.png" >/dev/null || exit 1; \
	done
	iconutil -c icns "$(ICONSET)" -o "$@"
	rm -rf "dist/$(APP).iconset"

dmg: app
	rm -rf "dist/dmg-staging"
	rm -f "$(DMG)"
	mkdir -p "$(DMG_STAGING)"
	cp -R "$(APP_BUNDLE)" "$(DMG_STAGING)/"
	ln -s /Applications "$(DMG_STAGING)/Applications"
	hdiutil create -quiet -volname "$(APP_NAME) $(VERSION)" -srcfolder "$(DMG_STAGING)" \
		-ov -format UDZO "$(DMG)"
	rm -rf "dist/dmg-staging"
	@echo "Built $(DMG)"

install-macos: app
	@test -d "$(APPLICATIONS)" || { echo "No folder $(APPLICATIONS)" >&2; exit 1; }
	rm -rf "$(APPLICATIONS)/$(APP_NAME).app"
	cp -R "$(APP_BUNDLE)" "$(APPLICATIONS)/"
	@echo "Installed $(APPLICATIONS)/$(APP_NAME).app"

uninstall-macos:
	@test -d "$(APPLICATIONS)" || { echo "No folder $(APPLICATIONS)" >&2; exit 1; }
	rm -rf "$(APPLICATIONS)/$(APP_NAME).app"
 
# Linux
package-linux: build
	rm -rf "dist/$(LINUX_NAME)"
	mkdir -p "dist/$(LINUX_NAME)"
	cp "$(RELEASE)/$(APP)" LICENSE README.md $(FONT_LICENSES) "dist/$(LINUX_NAME)/"
	cp packaging/linux/$(APP).desktop "dist/$(LINUX_NAME)/"
	cp $(ICON_256) "dist/$(LINUX_NAME)/$(APP).png"
	cp $(ICON_SVG) "dist/$(LINUX_NAME)/$(APP).svg"
	tar -C dist -czf "dist/$(LINUX_NAME).tar.gz" "$(LINUX_NAME)"
	rm -rf "dist/$(LINUX_NAME)"
	@echo "Built dist/$(LINUX_NAME).tar.gz"

install-linux: build
	install -Dm755 "$(RELEASE)/$(APP)" "$(DESTDIR)$(PREFIX)/bin/$(APP)"
	install -Dm644 packaging/linux/$(APP).desktop \
		"$(DESTDIR)$(PREFIX)/share/applications/$(APP).desktop"
	install -Dm644 $(ICON_256) "$(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps/$(APP).png"
	install -Dm644 $(ICON_SVG) "$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP).svg"
	install -Dm644 -t "$(DESTDIR)$(PREFIX)/share/doc/$(APP)" $(FONT_LICENSES)

uninstall-linux:
	rm -f "$(DESTDIR)$(PREFIX)/bin/$(APP)" \
		"$(DESTDIR)$(PREFIX)/share/applications/$(APP).desktop" \
		"$(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps/$(APP).png" \
		"$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP).svg"
	rm -rf "$(DESTDIR)$(PREFIX)/share/doc/$(APP)"

install: install-$(PLATFORM)

uninstall: uninstall-$(PLATFORM)


# Windows 
package-windows: build
	rm -rf "dist/$(WINDOWS_NAME)"
	rm -f "dist/$(WINDOWS_NAME).zip"
	mkdir -p "dist/$(WINDOWS_NAME)"
	cp "$(RELEASE)/$(APP).exe" LICENSE README.md $(FONT_LICENSES) "dist/$(WINDOWS_NAME)/"
	cd dist && tar -a -cf "$(WINDOWS_NAME).zip" "$(WINDOWS_NAME)"
	rm -rf "dist/$(WINDOWS_NAME)"
	@echo "Built dist/$(WINDOWS_NAME).zip"


# Shared 
icons:
	rsvg-convert -w 1024 -h 1024 $(ICON_SVG) -o $(ICON_1024)
	rsvg-convert -w 256 -h 256 $(ICON_SVG) -o $(ICON_256)

# Draws each screen offscreen with the real app (src/app/screenshots.rs).
# TMPDIR=/tmp because the test's settings folder, and the agent socket in it,
# live under TMPDIR, and a socket path must fit in 104 bytes; macOS's own
# TMPDIR is too long for that.
screenshots: $(SCREENSHOT_SRC)
	TMPDIR=/tmp SCREENSHOT_PROJECT="$(CURDIR)/$(SCREENSHOT_SRC)" \
	SCREENSHOT_OUT="$(CURDIR)/$(SCREENSHOT_PNG)" \
	$(CARGO) test --release --locked readme_screenshots -- --ignored --nocapture
	docs/screenshots/make-slideshow.sh $(SCREENSHOT_PNG)

$(SCREENSHOT_SRC):
	git clone --quiet --depth 1 --branch $(SCREENSHOT_TAG) $(SCREENSHOT_REPO) $@

clean:
	rm -rf dist
	$(CARGO) clean
