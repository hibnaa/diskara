# Security

Report vulnerabilities privately through *Security → Report a vulnerability* on GitHub. Please do not open a public issue. Include the version, the system and the steps. Only the latest version receives fixes.

## What matters most

- Handling of hostile file names, file contents, file systems and snapshots
- The optional administrator helper (`--read-file-table`) and its pipe
- Access to files beyond the rights of the current user

## Data

Diskara has no network code and sends nothing. It stores the following in `%LOCALAPPDATA%\Diskara` or `~/.local/share/diskara`:

- `*.dkx`: names, sizes and dates of indexed files. Contents are never stored.
- `settings.conf`: preferences, exclusions and, unless turned off, recent name searches.

Both can be deleted at any time, also in the settings. Anyone who can read your profile can read these files. Exclude folders whose names are confidential.
