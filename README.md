# SrcWranglr - A C/C++ Agentic Augmented Vulnerability Research Platform

**A self-contained AI/AAVR vulnerability-research workbench for C/C++: explore the code, find and confirm memory-safety bugs, and drive them toward an exploit — in one app.**

<a href="https://nbots.com/bot/srcwranglr-v1-8" target="_blank"><img src="https://nbots.com/badge.svg" alt="Verified on NBOTS.COM" width="200" height="54" border="0"></a>


SrcWranglr is a free, open-source desktop application for vulnerability research in C and C++ projects, dual-licensed under the AGPL-3.0 with a commercial option (see [License](#license)). Open a folder, pick a symbol, and follow its callers, dependencies, and uses alongside the source. Keep notes as you investigate, trace values across functions, and identify code worth reviewing or fuzzing — then confirm a bug and build toward a proof-of-concept without leaving the app.


![A tour of SrcWranglr on memcached: the trail view, call hierarchy, a data race, IPC map, fuzz targets and harness, a drafted Semgrep rule, a value trace, and the agent](docs/screenshots/slideshow.webp)

[Proven in the field](#proven-in-the-field) · [Highlights](#highlights) · [Quick start](#quick-start) · [Set up the AAVR agent](#set-up-the-aavr-agent) · [Features](#features) · [Limitations](#limitations) · [User guide](docs/guide.md) · [Algorithms](docs/algorithms.md) · [AI/LLM policy](#aillm-policy)


## Proven in the field

SrcWranglr has already helped find real, exploitable vulnerabilities in well-known open-source C/C++ projects — from memory corruption to remotely-triggered crashes, each reproduced end to end:

| Project | What SrcWranglr helped find |
|---|---|
| [MiniUPnP](https://github.com/miniupnp/miniupnp) | 10 vulnerabilities, including a pre-authentication root shell — a proven end-to-end local code execution against `minissdpd` |
| [nanoMODBUS](https://github.com/debevv/nanoMODBUS) | 16 confirmed memory-safety bugs in the Modbus RTU/TCP parsers, including out-of-bounds writes that overwrite a function pointer and redirect the library's next indirect call to an attacker-chosen address |
| [PHP](https://github.com/php/php-src) | 3 confirmed bugs: a stack buffer overflow reachable from `XMLWriter::openUri`, and two out-of-bounds reads in the SOAP WSDL cache deserializer |
| [UnrealIRCd](https://github.com/unrealircd/unrealircd) | A remotely-triggered integer-overflow abort (denial of service on hardened sanitizer builds) that any registered user can set off through channel mode `+H`, plus its server-to-server variants |
| [VLC](https://github.com/videolan/vlc) | 7 issues in media demuxers and parsers reachable from crafted media or network input: 3 out-of-bounds reads and several 100%-CPU denial-of-service hangs |
| [uftpd](https://github.com/troglobit/uftpd) | 6 confirmed issues in the FTP/TFTP daemon — among them a prefix-only root-containment check that lets siblings of the FTP root escape, a fail-open privilege drop, and a `PATH` argument that silently serves the tree as root — demonstrated together as two code-execution chains under documented preconditions |

## Highlights

- **Semgrep rules from the code you're reading.** Select a line, a range of lines, or several places that share a pattern, and **Find More Like This…** drafts a Semgrep rule, with exceptions for the checks and fixed code you point out. The **Semgrep Rules** window suggests rules for the project's own wrappers of risky calls and tests every rule with semgrep before it's saved.
- **Fuzz harnesses, ready to edit.** Project Triage ranks the functions worth fuzzing. **Harness…** drafts a libFuzzer harness, an AFL++ persistent-mode harness, a dictionary of the constants the code compares, and a Makefile that builds them from the files the function needs.
- **The IPC map of a project.** **Project Triage → IPC & Capabilities** (⌘⇧T) groups every IPC call by mechanism, each a click from its code. It covers pipes, sockets (Unix, netlink and network, told apart by `socket()`'s arguments), shared memory, message queues, signals, D-Bus, Mach/XPC, COM, RPC/ALPC and ioctl, plus process creation and dynamic loading. **Binaries & Hardening** does the same for built ELF, PE and Mach-O files from their imports, and lists their exploit mitigations.
- **Bug finders built in.** Argument-aware checks of about 300 risky functions; use-after-free and double-free; and data races, lock misuse, signal-handler races and check-then-use bugs. No build or compilation database needed.
- **An agent that does the legwork.** The AAVR agent works through SrcWranglr's own analysis instead of grepping. It builds the harnesses, runs them under sanitizers and reproduces crashes, with each command waiting for your approval. See [Set up the AAVR agent](#set-up-the-aavr-agent).

## The whole AAVR loop in one app

SrcWranglr is built to run the whole **AI-Assisted Vulnerability Research (AAVR)** loop in one application — find a candidate, confirm it, and drive it toward a working proof-of-concept — rather than stitching together a pile of separate tools:

- **Find.** Interactive graphs and cross references to get oriented, argument-aware checks of about 300 risky functions, a pointer-lifetime engine for use-after-free and double-free, a lockset checker for data races, lock misuse and signal-handler races, optional `Semgrep`/`cppcheck`/`flawfinder`/`CodeQL` and imported SARIF, git-history fix leads, and a prompt-injection tripwire.
- **Confirm.** A step-through **emulator** that runs a function over concrete inputs and flags a write past its buffer (CWE-787); an on-demand **agent review** of a function's memory operations; value traces that show whether input can reach a sink; and fuzz-target ranking by reach-ability and risk.
- **Exploit.** Generate editable **libFuzzer** and **AFL++** harnesses with a dictionary of the constants the code compares and a Makefile, then — with the built-in **AAVR agent** — build and run them under sanitizers, reproduce the crash, and work toward a proof-of-concept, each command waiting for your approval unless you hand it full control.
- **Record & hand off.** Notes, bookmarks, a journal, finding verdicts, a shareable audit bundle, a Markdown report, and a diagnostics log — so a whole engagement lives in one place.

Everything runs locally; only the agent talks to the outside, sending the code it reads to the model endpoint you choose. External analyzers and MCP clients are optional add-ons, not requirements: the graph, the built-in analysis, the emulator, the harness generation, and the agent (with your own model and key) all work on their own.

## Quick start

**Requires Rust 1.95 or newer.** Development and testing currently happen on macOS. Linux and Windows are not yet tested.

```bash
git clone https://github.com/jdefrancesco/SrcWranglr.git
cd SrcWranglr
cargo run --release --locked
```

Try the built-in demo from the start page, or choose **File → Open Project…** and select a C/C++ project folder. You can also open a project directly:

```bash
cargo run --release --locked -- ~/code/myproject
```

Indexing reads source directly; you do not need to build the project or provide a compilation database. It runs in the background, supports cancellation, and respects `.gitignore`. See [limitations](#limitations) for indexing and analysis boundaries.

`Semgrep`, `cppcheck`, `flawfinder`, and `CodeQL` are **optional**. Install them separately to use their integrations; the graph, navigation, and built-in analysis work without them. See [external analyzers](#bring-in-external-analyzers) for what each adds, and **File → Settings…** for tool discovery and editor options.

To use the agent, [set it up](#set-up-the-aavr-agent) next.

## Set up the AAVR agent

This is what turns `SrcWranglr` into an AWESOME harness that efficiently finds real vulnerabilities, generates PoCs, and crafts a report.

**NOTE: Before you kick off your agent, the workflow I normally use involves first running all the static analysis tools, which generate many findings. Remember you can generate per-project semgrep rules to apply and also auto-generate fuzz harnesses for AFL++/LibFuzzer but I personally let the agent dispatch fuzzing**

The agent runs the find → confirm → exploit loop over SrcWranglr's analysis. It runs two ways: inside `SrcWranglr` with a model you configure, or in [opencode](https://opencode.ai), which drives `SrcWranglr` through its MCP server. Set it up once:

1. **Install the AAVR skills.** They are the workflows an assessment follows: recon, attack surface, static analysis, triage, harness generation, fuzzing, crash triage, variant analysis and the report. opencode needs them to run an assessment, and the Agent pane's **Assessment** tab shows what they produce:

   ```bash
   cd aavr-opencode-skills
   ./install.sh            # --skills-only skips the slash commands
   ```

   Restart opencode afterwards. The [skills README](aavr-opencode-skills/README.md) covers a per-project install and an optional private Semgrep corpus. The in-app agent carries its own copy of the workflow, so it runs without them.

2. **Choose a model.** For the in-app agent, open **File → Settings… → Agent** and enter a model, an API key and the endpoint of any OpenAI-compatible chat API (left blank, it uses Z.ai's). For opencode, choose the model in opencode as usual.

3. **Connect opencode** (skip this if you only use the in-app agent). Click **Connect SrcWranglr to opencode** in the Assessment tab, or run:

   ```bash
   opencode mcp add --global srcwranglr -- /Applications/SrcWranglr.app/Contents/MacOS/srcwranglr --mcp
   ```

   Other MCP clients, such as Claude Code, can add the same command as a local server.

4. **Start an assessment.** Open a project, then use the **Agent** pane's **Assessment** tab:
   - **Run in SrcWranglr** runs the agent inside the app. It can build and run harnesses, fuzz and reproduce crashes.
   - **Start Assessment in opencode** opens opencode on the project in a terminal and runs the `aavr-orchestrate` skill with SrcWranglr's tools. You can also run `/aavr` in opencode yourself.
   - **Review new findings** has the in-app agent confirm or reject each finding that has no verdict yet, such as new Semgrep results or an imported report.

While it runs:

- **Follow it.** The **Calls** tab lists every tool call; click one to see the code it looked at, or tick **Follow the agent**. The Assessment tab shows the run's phases, candidates, attack surfaces, fuzz targets and crashes. Confirmed candidates also appear in Findings, tagged `AAVR agent`.
- **Approve or hand over control.** Each command the in-app agent wants to run waits for **Approve** or **Deny**. Any verdict that would dismiss a finding, clear a verdict, or touch a possible prompt injection waits for **Approve** or **Reject**. Tick **Auto-approve everything** to give the agent full control; it's off each time SrcWranglr starts. **Stop agent** halts the run and kills anything it's running.
- **What it can change.** The agent adds notes and journal entries marked `[agent]` below yours, imports SARIF reports, and records verdicts. It can't change or remove your notes, and its verdicts never make a project trusted.
- **Prompt-injection tripwire.** Comments and strings that read like instructions to an AI, or hide text in invisible characters, are findings. Confirm one and SrcWranglr withholds it from agents; unreviewed ones are marked wherever the agent sees them.

## Features

### See how the code fits together

The **Trail** view keeps the selected symbol in the center, its callers on the left, and what it calls or uses on the right. Members sit inside their class boxes, and large groups show a hidden-item count to keep the view readable.

- Follow calls, inheritance, type and member uses, and containment.
- Switch to **Call hierarchy** to explore a tree of calls from entry points or a function you select. Callees appear in source order, with recursion and additional callers marked.
- Click a resolved name in the source or a node in the graph to explore it. Step through declaration and use locations, then go back through your navigation history.
- Press **X** over any name for IDA-style cross references: every use and call, with the function each is in. It works for library functions like `memcpy` too.
- Click any name in the source to highlight it everywhere in the file.
- Jump to a symbol with fuzzy search, pan and zoom the graph, and open the current location in your preferred editor.

### Investigate code and find audit leads

| Task | What SrcWranglr provides |
|---|---|
| Review risky calls | Argument-aware checks of about 300 C library, POSIX, Windows, Linux kernel, and weak-crypto functions, a custom dangerous-functions list, and findings from `Semgrep`, `cppcheck`, `flawfinder`, and `CodeQL`. Filter results and record verdicts. |
| Catch pointer-lifetime bugs | An intraprocedural walk tracks each pointer's lifetime and flags a dereference or second free of a freed pointer — use-after-free (CWE-416) and double-free (CWE-415). Branch-aware: certain on every path is high severity, only some paths is medium. Opening the finding shows the pointer's freed-then-used timeline in the function; right-click any function → **Pointer Lifetimes** to see that matrix on its own. Click any point in a timeline (`freed L12`, `reassigned L13`) to jump to that line in the source. |
| Catch concurrency bugs | A lockset walk finds a global or `static` used by a thread and by code running alongside it, one of them writing, with no lock held at both places — data races (CWE-362). Threads come from `pthread_create`, `std::thread`, `CreateThread`, `kthread_run`, work items, timers and IRQ handlers. It also flags a lock still held on one return but not another, taken or released twice, or taken in both orders with another lock (deadlock); signal handlers that call unsafe functions or write shared data; and a path checked then opened by name (`access` → `fopen`). The project's own lock wrappers count as the lock they take. |
| Import SARIF results | Load SARIF reports from any tool, such as a CodeQL database built with your build, into Findings, with severity, CWE, and verdicts. SrcWranglr never builds your code. |
| Follow a value | Trace backward to its origin, forward to risky calls, or between a source variable and a call you choose. Each path links to its source lines. |
| Find related code | Draft `Semgrep` rules from a line, a range of lines, or several places that share a pattern, with exceptions for checks and fixed code. Manage your own and the project's rules in the **Semgrep Rules** window, which also suggests rules for the project's wrappers of risky calls. Find functions and blocks with similar syntax, or filter functions by library-call behavior. |
| Choose fuzz targets | Rank candidates using input reach-ability, risky calls, complexity, and signatures. Draft editable harnesses for `libFuzzer` and for AFL++'s persistent mode, with `TODO`s where manual work is needed, a dictionary of the constants the code compares, and a Makefile that builds them from the files the function needs. |
| Survey a project | **Project Triage** (⌘⇧T) shows languages, build metadata, function complexity and fuzz targets; an **IPC & Capabilities** tab grouping IPC calls by mechanism; and ELF/PE/Mach-O binaries with their hardening and the IPC their imports point to. |
| Review past fixes | Find commits whose messages suggest bug or security fixes, inspect the lines they still own in the current checkout, and list the CVEs they name, with links to NVD. |
| Audit a commit range | Compare the checkout with a tag, branch or commit: list the changed functions (most findings first), files and commits, mark changed lines in the source, and narrow Findings to the changed code. |

Input reach-ability helps prioritize findings. Value traces follow assignments, calls, returns, copies, out-parameters, and struct fields where supported. Both use syntax and heuristics; review the source to establish what a path means.

See the [user guide](docs/guide.md) for analysis behavior, examples, tool configuration, and limits.

### Bring in external analyzers

SrcWranglr runs these tools on the project and puts their results in **Findings**, next to its own checks, where you can filter them and record verdicts. Each one is optional. **File → Settings… → Tools** shows where each was found and how to install it.

| Tool | How SrcWranglr uses it |
|---|---|
| [Semgrep](https://semgrep.dev) | **Analyze → Run semgrep** runs offline (no registry, no metrics) with three sets of rules: SrcWranglr's own (use after free, double free, unchecked `malloc`, `realloc` leaks, and others), yours in `~/.config/srcwranglr/semgrep/`, and the project's in `.srcwranglr/semgrep/` once you trust the project. Write, test, and edit rules in **Analyze → Semgrep Rules…**, or draft them from code with **Find More Like This…**. A rule is checked with semgrep before it is saved. |
| [cppcheck](https://cppcheck.sourceforge.io) | **Analyze → Run cppcheck**. |
| [flawfinder](https://dwheeler.com/flawfinder/) | **Analyze → Run flawfinder**. |
| [CodeQL](https://codeql.github.com) | **Analyze → Run CodeQL** builds a database without compiling (`--build-mode=none`, so none of the project's build scripts run) and runs GitHub's `cpp-security-extended` queries. The database is built in a temporary folder and deleted afterwards. The first run downloads the query pack if it isn't installed. |
| Any tool that writes SARIF | **Analyze → Import SARIF Results…**. For a CodeQL database built with your build, run CodeQL yourself where you trust the build, then import its report: it is listed as `CodeQL (imported)`. |

The audited code can't silence these tools: SrcWranglr ignores its `// nosemgrep`, `cppcheck-suppress`, and `Flawfinder: ignore` comments, and lists each such comment as a finding of its own. None of them scans `.aavr/`, where the agent keeps its harnesses and crashes. **Run All Analyzers** runs all four; **Clear Findings** drops their results, imported reports, and the agent's, keeping SrcWranglr's own findings and your verdicts, so a rescan starts fresh.

Install them with `brew install semgrep cppcheck flawfinder` and `brew install --cask codeql`, or `pipx install semgrep flawfinder`, your system's `cppcheck` package, and the [CodeQL CLI](https://github.com/github/codeql-cli-binaries).

### Keep your investigation organized

- **Notes, bookmarks, and TODOs:** attach context to symbols and source lines, and browse TODO-style comments already in the code.
- **Journal:** keep a dated log of the audit in Markdown (what you did, theories, what to try next), each entry linked back to where you wrote it.
- **Sessions:** reopen a project where you left off, or save to a `.srcwranglr-session` file with ⌘S.
- **Audit bundles:** export notes, bookmarks, TODOs, verdicts, and your exploration position to a `.srcwranglr-audit` file. A teammate can preview and merge it into their own checkout.
- **Strings and documentation:** find string literals and their use sites, read project doc comments and Doxygen documentation, look up library functions in system man pages, or click the project's name to read its README, rendered from Markdown.
- **Customizable workspace:** arrange panes, choose source themes, symbol-list and top-bar fonts, and configure your editor and tool locations.

## Essential controls

| Action | Control |
|---|---|
| Open a project | ⌘O / Ctrl+O |
| Find a symbol | ⌘P / Ctrl+P |
| Open the command palette | ⌘⇧P / Ctrl+Shift+P |
| Find calls to a library function | ⌘P / Ctrl+P, then `!system` |
| Explore a symbol | Click it in the graph, symbol list, or linked source |
| Cross references to a name | Point at it in the source and press **X** |
| Open an `#include`d header | Point at it in the source and press **G** |
| Highlight a name in the file | Click it in the source; **Esc** clears |
| Note on a line | Point at a line and press **;** (or right-click it → **Add Note…**) to add or edit a note on that line — it shows as a dot in the gutter and is kept with the project's notes; the source file isn't changed |
| Return to the previous symbol | **◀ Back** |
| Trace a value, find similar code, or show docs | Right-click a source line (Shift-click line numbers to pick several) |
| Manage semgrep rules | **Analyze → Semgrep Rules…** |
| Open Project Triage | ⌘⇧T / Ctrl+Shift+T |
| Open settings | ⌘, / Ctrl+, |

See [all controls](docs/guide.md#controls) for pane layout, sessions, and analysis actions.

## Limitations

SrcWranglr uses tree-sitter for syntax-based indexing and heuristic name resolution. These boundaries matter when interpreting the graph and analysis:

- **Symbol identity:** overloads with the same name merge into one symbol. Same-named `static` functions in different files also merge in the index, which can affect graph relationships and reachability.
- **Language coverage:** macros are not expanded and `using namespace` is not followed. Global variables, enums, and general `typedef`/`using` aliases are not indexed yet; named `typedef struct` declarations are supported. Ambiguous references are left unlinked.
- **Analysis coverage:** unresolved indirect calls, function pointers, pointer aliases, and checks that constrain a value are not fully modeled. Reachability can include calls that do not receive the input, and a finding without an input tag is not proven unreachable. A displayed trace describes a possible path, not a confirmed vulnerability.
- **Resource limits:** indexing defaults to 100,000 source files and skips files larger than 2 MiB with a warning; raise the per-file limit in **Settings → Indexing** (up to 1 GiB) to take in large amalgamated or generated sources such as `sqlite3.c`. Analysis also has time and traversal limits and reports when a trace is cut short.
- **Harness drafts:** generated fuzz harnesses need review and may need changes before they compile, particularly around macros, include order, and project-specific types.
- **Running code:** SrcWranglr indexes the project and never builds or runs it — with one exception. When the in-app agent asks to run a command and you approve it, that command runs in the project folder, which executes code from the tree you are auditing. Treat an unfamiliar tree as hostile: read each command before approving it, and leave **Auto-approve everything** off for code you don't trust. The external MCP server never runs commands at all.

Detailed behavior is documented in the [user guide](docs/guide.md#limitations).

## Build a package

```sh
make package
```

This builds and packages SrcWranglr for the host platform, placing the results in `dist/`.

| Platform | Package | Installation |
|---|---|---|
| macOS | `.app` bundle and `.dmg`, ad-hoc signed by default | `make install` copies the app to `/Applications` |
| Linux | `.tar.gz` with the binary, desktop entry, and icons | `make install` uses `/usr/local` by default; supports `PREFIX` and `DESTDIR` |
| Windows | `.zip`; run `make` from Git Bash or MSYS2 | Extract the archive |

Packaging support for Linux and Windows is present; those platforms remain untested. See [packaging details](docs/guide.md#building-a-package) for signing and other build targets.

## Command line

```text
srcwranglr [PROJECT_DIR] [--symbol QUALIFIED_NAME] [--view trail|calls] [--triage]
srcwranglr --mcp [PROJECT_DIR]
srcwranglr --version
```

For example, open **LevelDB** at a function in the call hierarchy:

```bash
srcwranglr ~/code/leveldb --symbol leveldb::DBImpl::Write --view calls
```

Use `--triage` to open the project survey after indexing, and `--mcp` to serve a project to an AI agent ([setup](#set-up-the-aavr-agent)), such as `opencode mcp add --global srcwranglr -- /Applications/SrcWranglr.app/Contents/MacOS/srcwranglr --mcp`. See the [command-line reference](docs/guide.md#command-line) for all options.

## Development

Run the format check, Clippy, and tests:

```sh
make check
```

Re-draw the README's screenshots from the app itself (offscreen, on a pinned memcached release) and rebuild the slideshow; needs ImageMagick and libwebp:

```sh
make screenshots
```

Inspect the syntax tree of a C/C++ file:

```sh
cargo run --example dump_tree -- path/to/file.cpp
```

The core pipeline is:

```text
discover files → extract syntax → resolve names → CodeGraph → layout → render
```

Indexing lives in `src/index/`, graph layout and rendering in `src/graph/`, value tracing and analysis in `src/analysis/`, and application behavior in `src/app/`. See the [source map](docs/guide.md#how-it-works) and [development reference](docs/guide.md#development) for individual modules, headless indexing measurements, and harness export commands. [Algorithms](docs/algorithms.md) explains the techniques behind each feature: name resolution, tracing, input reachability, fuzz-target scoring, code matching, rule drafting, and git history.

Bug reports are especially useful with a small C/C++ example, the expected relationship or trace, the observed result, and your platform. [Open an issue](https://github.com/jdefrancesco/SrcWranglr/issues).

## Features planned

Planned additions include:

- Following values through pointer aliases.
- Richer semantic indexing and search beyond syntax shapes and call behaviors.
- Collecting useful seed corpora for fuzz targets.
- More tools for agents (source-to-sink paths and git history), and MCP prompts for explaining a function, triaging a finding, and drafting a rule from a description.


## About

I built `SrcWranglr` to help me browse and audit large C/C++ codebases for potential vulnerabilities and general understanding. In the past I tried *SourceTrail* which is defunct but I loved its graphing/datastructure view that I made sure would be a feature in SrcWranglr. *Understand* is a commercial tool which is clunky, slow, and massively overpriced in my opinion. Since I wanted to learn and develop my first large Rust project I figured `SrcWranglr` would be a perfect fit.. The core analysis code was written by hand; AI tools have assisted with GUI work, tests, and documentation.

Before the development of `SrcWranglr` I had written a similar tool in Python called *SlurceTrail* circa 2017. It was essentially just a prototype for testing out different static analysis techniques that are now working `SrcWranglr` features. Things like taint analysis, semantic/behavior matching, running a plethora of static analyzers over a codebase then parse out the false positives, etc..  Then came LLMs and I re-imagined the tool to also act as a super-harness for models. The tool does most of the initial heavy lifting and then you can fire up your agent to continue your analysis in several stages that I personally go through when I do Vulnerability Research on a given target. 

## AI/LLM Policy

This project was ported from software I had been working on years ago (see [About](#about)). I decided to perform a rewrite in Rust as I am forced to use it these days for various endeavors due to the hype around the language that I think is a bit misplaced. I will blame that on the "Rustaceans" who are relentless zealots that pushed Rust so hardcore that learning it has become a requirement if you do a lot of system development. The cult of Rust seems to have won now so you all can give it a rest... Sheesh.

When this project began, the core aspects of the code were **manually written** but AI assisted with:

1. The GUI. Writing UIs isn't something I find thrilling.
2. Documentation found in the repository.
3. The `Makefile` and various helper scripts.
4. Yak-shaving tasks that consume too much time for a one man army.

As the tool has grown, that balance has shifted. At this point the majority of the code may no longer be hand-written. The core analysis engine still reflects hand-crafted design decisions, but AI now does much of the actual authoring.

That being said, **blind usage of LLM output isn't acceptable if you plan to contribute to this project!** AI has become very useful but I am a strong believer that humans still need to be the primary drivers who still need a deep understanding of the code. Prototyping, helping debug difficult problems, and security reviews are also great uses of LLMs. So please, if you plan to help with the project make sure that AI is used as a **tool** and exercise discretion. AI Slop can easily derail an otherwise awesome project. End of rant...

## License

© 2026 Joseph DeFrancesco. Dual-licensed: use it under the [GNU AGPL-3.0](LICENSE) for open-source use, or under a commercial license. Shipping SrcWranglr (or a derivative) in a closed-source product, or running it as a hosted service without releasing your source, requires the commercial license. See [LICENSING.md](LICENSING.md) for details and how to ask about commercial terms.
