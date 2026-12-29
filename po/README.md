# Browser translations

Run `make -C po pot` to extract Rust and desktop messages and `make -C po update` to merge changes. Use `tr` for messages, `trn` for plurals, `trc` for context and `mark` for static strings translated later. Keep translator comments next to their message.

`make -C po check` validates every catalog and checks Czech against the template. `make -C po check-complete` installs the catalogs and reports gaps across the GNOME language list, and the Localization workflow runs the same check on the staged catalogs, so every language in `GNOME-LINGUAS` stays complete. Catalogs start with matching translations from the old UFLinux desktop entry, Files, Chess, RDS and the codec filter, and the browser's own messages are translated in place; when you merge a new template, use `msgmerge --no-fuzzy-matching -U` so a reworded message is dropped rather than carried as a guess. Untranslated messages fall back through gettext, and a regional variant borrows its parent language the way the session does. Browser pages and the Chromium runtime have their own localization.

`make -C po install DESTDIR=/path/to/stage` compiles the catalogs and merges desktop translations. The package installs the resulting launcher under the existing webbrowser.desktop ID.
