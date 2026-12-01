# Packaging Makefile for the UFLinux codec-filter extension.
#
# Plain make + Info-ZIP + POSIX shell. No build step: the extension itself is
# already plain HTML/CSS/JS, so "building" it means zipping a fixed set of files
# into a deterministic archive. `check-xpi` needs only python3; `check-startup`
# is the one target that needs node, and nothing that builds or installs the
# add-on runs it (the lint job does).
#
# Targets
#   make xpi               build a deterministic codec-filter@uflinux.xpi
#   make check-xpi         build it and verify the archive + manifest
#   make check-startup     run the background script's startup behaviour against
#                          stubbed WebExtension APIs (needs node)
#   make probe             build the native probe (delegates to host/)
#   make selftest-probe    compile and run the probe's --selftest
#   make install-probe     install the probe binary
#   make install-manifest  render + install the native-messaging manifest
#   make clean             remove build artefacts
#
# Variables
#   OUT         path of the produced xpi (default ./codec-filter@uflinux.xpi)
#   PREFIX      install prefix for the probe. The APKBUILD uses
#               PREFIX=/usr/lib/uflinux-webbrowser, so the binary lands at
#               /usr/lib/uflinux-webbrowser/bin/uflinux-codec-probe
#   DESTDIR     staging root, passed through to host/Makefile
#   DEST        directory the native-messaging manifest is installed into
#               (default /usr/lib/mozilla/native-messaging-hosts; the file is
#               named after the host, uflinux_codec_filter_host.json)
#   PROBE_PATH  absolute probe path baked into that manifest
#               (default $(PREFIX)/bin/uflinux-codec-probe)
#
# Set SOURCE_DATE_EPOCH (seconds since the epoch, e.g. abuild's build date)
# for reproducible archives: staged members are stamped with it and stored in
# sorted order without directory entries, so two builds of the same tree are
# byte-identical. Info-ZIP 3.0 does not read the variable itself, hence the
# explicit touch below.

PREFIX      ?= /usr/lib/uflinux-webbrowser
PROBE_PATH  ?= $(PREFIX)/bin/uflinux-codec-probe
DEST        ?= /usr/lib/mozilla/native-messaging-hosts
OUT         ?= $(CURDIR)/codec-filter@uflinux.xpi
PYTHON      ?= python3
NODE        ?= node
MAKEFLAGS   += --no-print-directory

EXT_ID    := codec-filter@uflinux
BUILD     := build
STAGE     := $(BUILD)/xpi-stage
PROBE_DIR := host

# Everything that belongs inside the xpi. host/ (the C probe and the native
# manifest template), test/ (the node harness) and this Makefile are packaging
# inputs, not content.
XPI_FILES := manifest.json codecs.json README.md background.js \
             content/bootstrap.js content/mediacapabilities.js content/sdp.js \
             options/options.html options/options.js

all: xpi

# ---------------------------------------------------------------- xpi ------
xpi:
	@set -e; \
	for f in $(XPI_FILES); do \
		test -f "$$f" || { echo "xpi: missing $$f" >&2; exit 1; }; \
	done; \
	out='$(OUT)'; \
	case $$out in /*) ;; *) out=`pwd`/$$out ;; esac; \
	mkdir -p `dirname $$out`; \
	rm -rf $(STAGE); mkdir -p $(STAGE); \
	for f in $(XPI_FILES); do \
		mkdir -p $(STAGE)/`dirname $$f`; \
		cp -p "$$f" "$(STAGE)/$$f"; \
	done; \
	if test -n '$(SOURCE_DATE_EPOCH)'; then \
		ts=`date -u -d '@$(SOURCE_DATE_EPOCH)' +%Y%m%d%H%M.%S 2>/dev/null \
		  || date -u -r $(SOURCE_DATE_EPOCH) +%Y%m%d%H%M.%S 2>/dev/null \
		  || echo 202401010000.00`; \
		find $(STAGE) -exec touch -t "$$ts" {} + 2>/dev/null \
		  || find $(STAGE) -exec touch -t "$$ts" {} \;; \
	fi; \
	rm -f $$out; \
	( cd $(STAGE) && find . -type f | sed 's|^\./||' | LC_ALL=C sort \
	  | zip -X -9 $$out -@ >/dev/null ); \
	echo "wrote $$out"

# Verify the archive Firefox will load: valid zip, MV2 manifest with the
# right id at the root, and every expected member present.
check-xpi: xpi
	@$(PYTHON) -c "import json,sys,zipfile; \
	z=zipfile.ZipFile('$(OUT)'); \
	names=set(z.namelist()); \
	assert z.testzip() is None, 'corrupt member'; \
	m=json.loads(z.read('manifest.json')); \
	assert m['manifest_version']==2, 'not Manifest V2'; \
	g=m.get('browser_specific_settings',{}).get('gecko',{}) or m.get('applications',{}).get('gecko',{}); \
	assert g.get('id')=='$(EXT_ID)', 'bad extension id: %r' % g.get('id'); \
	want=set('$(XPI_FILES)'.split()); \
	assert want<=names, 'missing members: %s' % sorted(want-names); \
	assert not set(n for n in names if n.endswith('/')), 'directory entries present'; \
	print('\n'.join(sorted(names))); \
	print('ok: $(EXT_ID), %d members' % len(names))"
	# Two things that fail *silently* at runtime and can only be caught here:
	#  * "webRequest" absent -> background.js guards its listener with
	#    `if (browser.webRequest)`, so the re-write on navigation just stops
	#    happening and nothing anywhere complains.
	#  * strict_min_version below 128 -> `world: MAIN` in content_scripts is a
	#    128+ feature. On an older browser the key is ignored, the scripts load in
	#    the isolated world, and every patched API patches the wrong world: the
	#    extension looks installed and filters nothing.
	@$(PYTHON) -c "import json,zipfile; \
	m=json.load(open('manifest.json')); \
	assert 'webRequest' in m['permissions'], 'manifest.json: webRequest permission missing'; \
	cs=m['content_scripts'][0]; \
	assert cs.get('world')=='MAIN', 'content scripts are not MAIN world'; \
	min_=m['browser_specific_settings']['gecko']['strict_min_version']; \
	assert int(min_.split('.')[0])>=128, 'strict_min_version %s is below 128, which world:MAIN requires' % min_; \
	print('ok: permissions and strict_min_version consistent with world:MAIN')"
	# The content script's shipped default must be the catalogue's defaults, or a
	# document that loads before the probe answers filters with a list nobody
	# chose. Checked against the bytes inside the archive, not the working tree.
	@$(PYTHON) -c "import json,re,zipfile; \
	z=zipfile.ZipFile('$(OUT)'); \
	cat=json.loads(z.read('codecs.json')); \
	want=sorted(f['family'] for f in cat['families'] if f.get('default_allowed') or f.get('allow_without_hardware')); \
	src=z.read('content/bootstrap.js').decode('utf-8'); \
	m=re.search(r'DEFAULT_ALLOW_LIST = \[([^]]*)\]', src); \
	assert m, 'DEFAULT_ALLOW_LIST not found in the shipped content/bootstrap.js'; \
	got=sorted(re.findall(r'\"([a-z0-9.]+)\"', m.group(1))); \
	assert got==want, 'shipped default allow-list %s != codecs.json defaults %s' % (got, want); \
	print('ok: default allow-list matches codecs.json: %s' % ' '.join(want))"
	# The native host registration, which fails silently in the worst way. Firefox
	# looks the host up as "<name>.json" under native-messaging-hosts/ and validates
	# that name before it spawns anything - word characters only, with dots allowed
	# between them - so a hyphen (or a template and a background.js that disagree
	# about the name) makes sendNativeMessage() throw "Application not found": the
	# probe never runs, the options page says "built-in defaults", and AV1 and HEVC
	# are denied on machines that have the hardware for them. The browser logs
	# nothing the user will find, so this is the check that has to catch it.
	@$(PYTHON) -c "import json,re,zipfile; \
	z=zipfile.ZipFile('$(OUT)'); \
	m=re.search(r'var HOST = \"([^\"]+)\"', z.read('background.js').decode('utf-8')); \
	assert m, 'background.js: HOST constant not found'; \
	host=m.group(1); \
	assert re.match(r'^[A-Za-z0-9_]+(\.[A-Za-z0-9_]+)*$$', host), \
	  'native host name %r is not valid for Firefox, which allows letters, digits, underscores and dots only' % host; \
	tmpl=open('$(PROBE_DIR)/native-manifest.json.in').read(); \
	data=json.loads(re.sub(r'\"path\"\s*:\s*\"[^\"]*\"', r'\"path\": \"/bin/true\"', tmpl)); \
	assert data['name']==host, 'the host is %r in native-manifest.json.in but %r in background.js' % (data['name'], host); \
	assert data['type']=='stdio', 'native manifest type %r is not stdio' % data['type']; \
	assert '$(EXT_ID)' in data.get('allowed_extensions',[]), 'native manifest does not allow $(EXT_ID)'; \
	print('ok: native host %s is named the same everywhere and Firefox would load it' % host)"

# ----------------------------------------------------------- behaviour ------
# What background.js does on a session start, against stubbed WebExtension APIs:
# how many times the host is spawned, how often codecs.json is read, and what is
# published before the probe answers. A missing node is an error rather than a
# silent skip, because these are the checks no browser is going to run for us.
check-startup:
	@command -v $(NODE) >/dev/null 2>&1 || { \
		echo "check-startup: $(NODE) not found; test/startup.js needs it" >&2; exit 1; }; \
	$(NODE) test/startup.js

# -------------------------------------------------------------- probe ------
probe:
	$(MAKE) -C $(PROBE_DIR) all

selftest-probe:
	$(MAKE) -C $(PROBE_DIR) selftest

install-probe:
	$(MAKE) -C $(PROBE_DIR) install PREFIX=$(PREFIX) DESTDIR=$(DESTDIR)

# Render host/native-manifest.json.in (substitutes ${PROBE_PATH}) and install the
# result as $(DEST)/<host name>.json, i.e.
# $(DEST)/uflinux_codec_filter_host.json. host/Makefile reads that name out of the
# template, so it cannot disagree with the manifest's own "name".
install-manifest:
	$(MAKE) -C $(PROBE_DIR) install-manifest \
		PREFIX=$(PREFIX) PROBE_PATH=$(PROBE_PATH) \
		MANIFESTDIR=$(DEST) DESTDIR=$(DESTDIR)

clean:
	$(MAKE) -C $(PROBE_DIR) clean
	rm -rf $(BUILD)
	rm -f $(OUT)

.PHONY: all xpi check-xpi probe selftest-probe install-probe install-manifest clean
