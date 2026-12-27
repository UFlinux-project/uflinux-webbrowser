# Browser translations

Run `make -C po pot` to extract Rust and desktop messages and `make -C po update` to merge changes. Use `tr` for messages, `trn` for plurals, `trc` for context and `mark` for static strings translated later. Keep translator comments next to their message.

`make -C po check` validates every catalog and checks Czech against the template. `make -C po check-complete` reports gaps across the GNOME language list. Czech is complete. Other catalogs start with matching translations from the old UFLinux desktop entry, Files, Chess, RDS and the codec filter. Untranslated messages fall back through gettext. Browser pages and the Chromium runtime have their own localization.

`make -C po install DESTDIR=/path/to/stage` compiles the catalogs and merges desktop translations. The package installs the resulting launcher under the existing webbrowser.desktop ID.
