# Changelog

All notable changes to EditAR are documented here. Write for people using EditAR,
not for the commit log. Every release needs a section: it becomes the notes of the
release that the update window links to.

## [0.1.7] - 2026-12-28

### New

- **Reply to a message**, yours or of the agent, like in any messaging app: with its button, with a right click or with Ctrl+Up from the message box (Cmd+Up on macOS). The message you reply to shows on top of yours, and clicking it takes you there. You can also select a piece of any message and quote only that.
- **Go back to any message.** Pick one of your messages and the chat returns to that moment, ready for you to write it differently; in a Git project, the files can return with it. "Agent: Undo going back" brings everything again. You can also continue from any message, recent or old, in another chat and leave yours as it is. With Claude Code; other agents, if they support it.
- **Side chats.** "Ask in side chat" opens another chat next to yours to clear up a doubt without interrupting the agent or filling its conversation. With Claude Code it already knows what you have talked about; other agents may start only with what you quote. If the answer is useful, bring it to your chat with one button.
- **See what each subagent is doing.** When the agent splits the work, each subagent shows its current step in the chat and in the summary of the full window. Click one to follow everything it does, or stop only that one. Works with the agents that report their subagents, such as Claude Code.

### Fixed

- Escape closes the right-click menu of the chat.

## [0.1.6] - 2026-12-26

### New

- **Open the folder where you keep all your projects.** EditAR finds the Git repositories inside it, also the ones you clone later, and shows first the ones with something pending. Source control, the branch and the marks in the editor follow the file you are in, and the name on top of source control opens a list to search and switch. From the keyboard, Ctrl+K R picks a repository and Ctrl+K G goes to the next one with changes (Cmd+K on macOS); with Vim keys, Space g s and Space g n. Thanks to @sergiomontesa for the idea ([#2](https://github.com/znxr/EditAR/issues/2)).
- **Use Git without the mouse.** Commit, push, pull, fetch, stage, discard, stash and undo the last commit are in the command palette, and the common ones under Space g with Vim keys. So are renaming, duplicating or trashing the open file, starting or switching chats, and creating pull requests or API requests.
- **Open the right-click menu of what is selected from the keyboard** with Shift+F10 or the menu key, or with m in the lists when you use Vim keys.
- **Images in the chat open in front**, also when the chat fills the window. Right click them to open them with another app, find them in their folder or copy them.

### Better

- Big folders are lighter: a new or deleted file updates only its own place in the list, and Go to file opens without copying it.
- Language servers start in the project of each file. In a folder with many projects only the last three you used keep running, and you can change that number in Settings. If your computer runs low on memory, only the ones of the project you are in stay on.

### Fixed

- Slash commands such as /compact or /remote-control work also when a file is open: the file was sent along and the agent read the command as plain text. /clear starts a new chat.
- Compacting a conversation tells you when it finishes and how much it freed.
- When comparing with a branch, the arrows keep moving through the list after opening a file.
- With several projects open, the number on the source control icon counts only the one you chose.
- Pressing Enter right after typing in Go to file waits for the result instead of opening another file.
- In very large projects, typing fast in Go to file no longer makes it wait for searches you already left behind.
- The branch and the changes show up also while something keeps writing files, such as a build.
- Language servers that were busy could stay open after being stopped.

## [0.1.5] - 2026-12-25

### New

- **Your notes stay.** Close EditAR without saving and your blank notes and unsaved changes are there when you come back, in the same tabs. If a file changed in the meantime, EditAR tells you and asks before replacing it. Prefer to be asked when closing? Turn off "Keep unsaved changes" in Settings.

### Fixed

- On Windows the window moves again when you drag it by the title bar, also on the welcome screen, and its top edge can be resized.
- On macOS the whole title bar moves the window, not only its upper part.
- On Linux with X11 the window also moves from the title bar of EditAR.
- On Linux, the close button no longer skips the check for running terminals.

## [0.1.4] - 2026-12-25

### New

- **Change many files at once.** Search for something and edit every result in a single tab.
- **Smarter replace.** Change every call to a function in your project, whatever is inside it, and check the result before saving.
- **See a function without leaving your file.** Alt+F12 opens it right there, and you can edit it too.
- **When did it break?** EditAR tries your older commits and finds the one that broke a test. Your files are not touched.
- **The film of a file.** Drag a timeline to watch a file change over time, and bring back anything you lost.
- **Huge pull requests, no waiting.** Even the ones with thousands of commits or files.
- **Pull request comments look like on GitHub**, with images, quotes and mentions.
- **Your own Run button.** Choose which command it runs in each project.
- **Commit messages that sound like you.** The agent learns from the ones you already wrote.
- **Search inside the Markdown preview.**
- **The word under your cursor is softly marked** everywhere else it appears.
- **Coming from Zed?** EditAR now uses the language server options of your project.

### Better

- Agent settings are easier to find your way around.
- If something is missing to find a definition, EditAR tells you what to install.

### Fixed

- EditAR stays fast with hundreds of open tabs.
- Settings files with comments open correctly and no longer show false errors.

## [0.1.3] - 2026-12-24

### Added

- **Folders on other computers.** Open a folder over SSH or inside a running container from the command palette. Git, the terminal, tests and language servers run there. If the connection drops you keep working, and your changes are sent when it is back.
- **Work tickets.** GitHub Issues, Jira and Trello in one panel. See the current sprint, the next one and the backlog, filter by status, person, type, priority or project, and create tickets. Each ticket shows its branches and pull requests, and lets you change its status and who does it, comment with @ mentions, start a branch or give it to the agent. EditAR never changes a ticket on its own.
- **AI completion** with GitHub Copilot, suggested as you type, also inside brackets and in files you have not saved yet. Its icon in the status bar shows your account and how much you have used.
- **Agent catalog.** Search and install more than 40 coding agents from the open registry of the Agent Client Protocol, such as Cursor, Goose or Cline, and see when one has a new version. Agents that sign in from a terminal now work too, and the ones that ask to trust a folder, such as Cursor, have a button for it.
- **Better tools for your agent.** It can rename a symbol everywhere, move a file and update its imports, apply the fixes of the language server, see who calls a function, run only the tests that use a file, follow a route to the database, read why CI failed and, if you let it, read the ticket you are working on.
- **References next to your functions.** See how many places use each function or type and press to go to them. Available when the language server knows it, such as Rust and TypeScript.
- **Move files without breaking imports.** Rename a file, or drag it to another folder, and the files that use it are updated when the language server can do it. You review and save them.
- **Edit both tags at once.** Change an HTML or JSX tag and its pair changes too.
- **Format selection**, from the command palette.
- **Remove an agent** or Copilot from Settings, Agent: it disconnects and deletes the download.
- **Several agent tasks at once.** Each one works on its own copy of the project, and you choose which result to bring back.
- **The agent proves its work.** After it changes code, the tests that use that code run and you see the result. It can also use the debugger.
- **Why did CI fail?** See the lines that matter from a failed check, run it again or ask the agent to fix it.
- **Create pull requests** from the editor.
- **Follow a route to the database.** See which code and which tables a request uses, and open the table in Cryo. Reads Laravel, Express, Nest, Next, FastAPI, Flask, Go and similar.
- **Work summary** for your daily or weekly, by hand or on the days and time you choose.
- **More services for the agent.** Connect any MCP server from Settings.
- **File icons.** See and install more than 150 icon packs from Open VSX and Zed, or the icons of the Nerd Fonts. You can also use a folder with your own pictures, or change a single icon from the menu of a file.
- **Your own languages.** Add colors and a language server for a language EditAR does not know.
- **Drag tabs** to reorder them, move them to another group or split the editor.
- **High contrast** and **Reduce motion**, in Settings, Appearance.
- After an unexpected close, EditAR offers to open a GitHub issue with the error. You read it first and send it yourself. You can turn this off.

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
