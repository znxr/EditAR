# Changelog

All notable changes to EditAR are documented here. Write for people using EditAR,
not for the commit log. Every release needs a section: it becomes the notes of the
release that the update window links to.

## [0.1.1] - 2026-12-22

### Fixed

- On Windows, agents and language servers failed to install with "The path cannot be traversed because it contains an untrusted mount point" when EditAR had been opened by its installer.

## [0.1.0] - 2026-12-21

First public version.

### Added

- A code editor drawn on the GPU, with highlighting for more than 40 languages, several cursors, folding, minimap, sticky scroll, find and replace, and local history of every file.
- Language servers, formatters and linters installed from the editor, with completion, errors, navigation, rename and quick fixes.
- Several projects in one window, with their own Git, servers, search and API requests.
- Coding agents in a side panel: Claude Code, Codex, Gemini CLI, OpenCode or any agent that speaks ACP. They can see and control the editor, and show pictures in the chat.
- A proactive agent that notices when a change breaks other files and offers to fix them.
- Git: stage by file or by change, commit, branches, stashes, a graph of the whole history, blame and comparison with any branch.
- An API client with folders, variables and import from OpenAPI, Postman, cURL and Laravel routes.
- Integrated terminal with tabs and splits, Docker containers, a toolbox of converters, and forms for .env, JSON, YAML and TOML files.
- Markdown preview with math and diagrams, and an image viewer.
- An optional Vim mode, and import of settings, themes and shortcuts from VS Code, Zed and JetBrains.
- EditAR asks before trusting a project that is new to you. Until then you can read and edit it, but nothing in it can run.
- Pinned tabs, and tabs that move to the start or the end.
- Updates from inside the app: EditAR checks the signature and the checksum of each download, and goes back to the previous version if the new one does not open.
