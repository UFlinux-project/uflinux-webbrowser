# Native-messaging probe for the UFLinux codec-filter extension.
# POSIX only, no GLib. Requires the libdrm and libva development packages
# (APKBUILD: makedepends="libdrm-dev libva-dev linux-headers").
#
# Note the explicit -lva-drm: pkg-config's `libva` covers only libva.so itself,
# while vaGetDisplayDRM() — the only display constructor this probe uses — lives
# in libva-drm.so.

PREFIX      ?= /usr/local
BINDIR      ?= $(PREFIX)/bin
PROBE       := uflinux-codec-probe
CC          ?= cc

PKG_CONFIG  ?= pkg-config
# pkg-config already points at the libdrm header dir (…/include/libdrm), which
# is what <xf86drm.h> needs in order to find <drm.h>.
# stderr is silenced so that targets which do not compile (manifest, install)
# stay quiet on machines without the dev packages; a real build still fails
# loudly, just with the compiler's own message.
PKG_CFLAGS  := $(shell $(PKG_CONFIG) --cflags libdrm libva 2>/dev/null)
PKG_LIBS    := $(shell $(PKG_CONFIG) --libs libdrm libva 2>/dev/null) -lva-drm

CFLAGS      ?= -O2 -g
CFLAGS      += -std=c11 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Wno-unused-parameter
LDFLAGS     ?=

OBJS := uflinux-codec-probe.o

all: $(PROBE)

$(PROBE): $(OBJS)
	$(CC) $(CFLAGS) $(LDFLAGS) -o $@ $(OBJS) $(PKG_LIBS)

uflinux-codec-probe.o: uflinux-codec-probe.c
	$(CC) $(CFLAGS) $(PKG_CFLAGS) -c -o $@ $<

# Compile-and-run check that needs no GPU: prints the JSON it would advertise.
selftest: $(PROBE)
	./$(PROBE) --selftest | $(or $(PYTHON),python3) -m json.tool

install: all
	install -d $(DESTDIR)$(BINDIR)
	install -m 0755 $(PROBE) $(DESTDIR)$(BINDIR)/$(PROBE)

# The native-messaging manifest Firefox reads. The APKBUILD renders this file
# with the absolute probe path and installs the result to
#   /usr/lib/mozilla/native-messaging-hosts/<name>.json
# `make manifest PROBE_PATH=… MANIFESTDIR=…` does the same thing locally.
#
# The file is named after the "name" inside it, because that is how Firefox finds
# it: it joins the directory with "<name>.json" and then refuses the manifest if the
# two disagree. Reading the name out of the template instead of writing it here a
# second time is what keeps the pair from drifting apart, and the pattern check is
# Firefox's own: it validates the name against ^\w+(\.\w+)*$ before spawning
# anything, so a hyphen here is a probe that never runs.
MANIFEST_IN   := native-manifest.json.in
MANIFEST_NAME := $(shell sed -n 's/^[[:space:]]*"name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' $(MANIFEST_IN) | head -1)
MANIFEST      := $(MANIFEST_NAME).json
PROBE_PATH    ?= $(BINDIR)/$(PROBE)
MANIFESTDIR   ?= /usr/lib/mozilla/native-messaging-hosts

ifeq (,$(shell printf '%s' '$(MANIFEST_NAME)' | grep -Eq '^[A-Za-z0-9_]+(\.[A-Za-z0-9_]+)*$$' && echo ok))
$(error $(MANIFEST_IN): host name "$(MANIFEST_NAME)" is not valid for Firefox, which allows only letters, digits, underscores and dots)
endif

manifest:
	sed 's|\$${PROBE_PATH}|$(PROBE_PATH)|g' $(MANIFEST_IN) > $(MANIFEST)

install-manifest: manifest
	install -d $(DESTDIR)$(MANIFESTDIR)
	install -m 0644 $(MANIFEST) $(DESTDIR)$(MANIFESTDIR)/$(MANIFEST)

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/$(PROBE)
	rm -f $(DESTDIR)$(MANIFESTDIR)/$(MANIFEST)

clean:
	rm -f $(PROBE) $(OBJS) $(MANIFEST)

.PHONY: all selftest install install-manifest manifest uninstall clean
