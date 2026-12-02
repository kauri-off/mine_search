# ADR 0009 Store and render untrusted report data

Status: Accepted

Server-controlled report fields pass through SQLite, browser HTML, and CSV export. Apply the rules for each destination separately.

- Strip NUL from text and recursively from JSON strings and keys before persisting. This keeps embedded NUL out of the catalog’s display and search fields. The worker applies the same normalization before journaling a report.
- Accept only inline favicon images. A remote URL would make the dashboard browser contact the scanned host.
- Allow only palette names and valid hex colors in generated HTML style attributes. For vanilla compatibility, a legacy section-sign color replaces active formatting, and the reset code clears formatting and restores white.
- Guard spreadsheet formula prefixes in server-controlled CSV fields independently of quoting CSV delimiters and quotes.
