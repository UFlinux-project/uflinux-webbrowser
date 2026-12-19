# Translating the codec filter

English source text is the fallback. Maintain UTF-8 PO catalogs beside this file.

Nothing is extracted from the JavaScript. The strings live in `messages.json`,
which maps a stable key to the English text, and the `tr()` calls in
`options/options.js` and `strings.js` name those keys; `make pot` writes the
template from that JSON (through xgettext, over a generated listing of the
values, so the catalog order is the JSON order). A key is part of the API
between the page and the catalogs, so add a key with its English text here
rather than renaming one that ships.

Run these commands from this directory.

    make pot
    # For a new language, replace fr with its locale code, and add that code to
    # GNOME-LINGUAS and to locales.json (tag, display name, POSIX locale, dir).
    msginit --locale=fr --input=uflinux-codec-filter.pot --output-file=fr.po
    # After source changes, merge existing work and review fuzzy entries.
    make update
    make check
    make install DESTDIR="$(mktemp -d)"

Edit msgstr fields, preserving placeholders, command options, keyboard
mnemonics and trailing semicolons in desktop keywords. Keep all plural forms
required by the language. Czech uses three forms (1, 2-4, other). The build
checks every catalog (`msgfmt --check`, and that every code in GNOME-LINGUAS
has a file) and requires a complete Czech translation of the template, because
Czech is the language the packaging is reviewed in. Commit the PO and POT
files. Compiled MO files belong in the package, not in the tree.

The template carries no `POT-Creation-Date`, so regenerating it from an
unchanged `messages.json` is a no-op and CI can require the tree to be clean.

`make install` is how the catalogs reach the system locale directory. The
browser does not read them: when the extension itself is packaged,
`make xpi` in the parent directory runs `build.py` on the staging directory,
which compiles each catalog with `msgfmt` and writes it out as Firefox wants
it, `_locales/<tag>/messages.json`, with the base language as a fallback for
regional variants (`ca@valencia` from `ca`, `zh_HK` from `zh_TW`). Firefox then
shows the UI language, and the language menu on the diagnostics page can pick
another one; both read the generated `locales.json`, so the menu is exactly the
set of catalogs that ships. Run `make check-xpi` from the extension directory
to build the archive and inspect what came out.
