# Changelog

All notable changes to EditAR are documented here. Write for people using EditAR,
not for the commit log. Every release needs a section: it becomes the notes of the
release that the update window links to.

## [0.1.2] - 2026-12-22

### Changed

- **Find references** now shows where each use is: grouped by file, with the function around it and the code at the side as you move. Filter by calls, writes, imports or tests with Tab, or type to narrow it down. Ctrl+Enter opens beside, and F4 goes to the next result after closing. Callers and multiple definitions use the same view.

### Fixed

- Odin files now show the current function above the code.
- EditAR now finds the language servers you already have on your computer for Odin, Zig, Lua, Clojure, Elixir, Haskell, Nix, LaTeX, Terraform, Nim, Crystal, D, V and Kotlin, so going to a definition, finding references, renaming and errors work. If you do not have one, it offers to install it.

## [0.1.1] - 2026-12-22

### Added

- **Debugger.** Pause your program, go step by step and see the values next to the code. For C, C++, Rust, Python, JavaScript, TypeScript, Go and PHP.
- **Tests.** Run your tests and see next to each one if it passed, or why it failed. Works with Rust, Go, Python, JavaScript, TypeScript and PHP, and can show which lines your tests reach.
- **Pull requests.** Read, comment, approve and merge GitHub pull requests without leaving the editor. Needs the GitHub CLI.
- **Split editor.** See up to four files at once, side by side or one above another.
- **Git conflicts.** Compare both versions and choose what to keep. If you use AI, the agent can suggest a solution for you to review.
- **Smaller commits.** Stage only the lines you select.
- **Find your way in the code.** Go to any function or class of the project and see where a function is called from.
- **Hints in the code.** See types and parameter names while you read. You can turn them off in Settings.
- **Chat summary.** With the chat at full width, see the plan of the agent, the files it changed and your previous chats.
- **95 languages with colors.**
  - New: PowerShell, Groovy, Gradle, CMake, Erlang, Clojure, Odin, Solidity, GDScript, XML, INI, Objective-C, Julia, OCaml, F#, Pascal, Fortran, Ada, Nim, D, Crystal, V, Verilog, VHDL, Assembly, Visual Basic, Lisp, Elm, Gleam, Haxe, GLSL, HLSL, WGSL, Fish, Batch, Tcl, Vim script, CoffeeScript, Just, Raku, Diff, reStructuredText, Pug, Twig, Handlebars, EJS, ERB, Razor, logs and ignore files.
  - Now with colors: C++, C#, Ruby, Kotlin, Swift, Dart, SQL, Lua, Elixir, Zig, Haskell, Scala, Perl, R, Dockerfile, Terraform, GraphQL, Prisma, Protobuf, Nix, LaTeX and Makefile.

### Fixed

- EditAR could close by itself on Windows and macOS when a long name did not fit, for example a file or a commit with accents.
- Agents and language tools could fail to install on Windows.
- Some programs started by EditAR kept running after being stopped on Linux and macOS.
- Lists with long items looked broken in the chat and in previews.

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
