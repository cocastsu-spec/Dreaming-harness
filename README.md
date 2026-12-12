<p align="center">
  <img src="./.github/readme/dreaming-harness.png" width="100%" alt="Dreaming Harness — a crescent moon towing a paper boat through a sea of clouds" />
</p>

<p align="center"><strong>One workspace for a team of coding agents.</strong><br/>
<em>An impossible dream, held together by a few fine threads.</em></p>

<p align="center">
  <strong>English</strong> · <a href="./README.vi.md">Tiếng Việt</a>
</p>
<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#a-mission-in-practice">How it works</a> ·
  <a href="#built-on-open-source">Integrations</a> ·
  <a href="#inside-the-repo">Source map</a>
</p>

**Dreaming Harness** helps you split a feature across coding agents, see which tasks are waiting on others, and review the exact commit each agent submits. When a change needs another pass, you can send the finding back to the agent that wrote it.

I wanted to close my laptop at night and come back to three clear answers in the morning. *What changed? What’s stuck? What needs my judgment?* The dream is to build something ambitious on your own without spending the day copying messages between chat windows.

> [!NOTE]
> **Experimental · D1.** Dreaming is an independent, unofficial fork of [T3 Code](https://github.com/pingdotgg/t3code). It is not affiliated with, endorsed by, or maintained by T3 Tools. The full workflow is still being tested across providers.

## Quick start

Install Git, Node.js `26.13.1`, and pnpm `12.14.0`. The project pins both versions in [package.json](./package.json).

```sh
git clone https://github.com/cocastsu-spec/Dreaming-harness.git
cd Dreaming-harness
pnpm install
pnpm dev:desktop
```

For the web client and server, run `pnpm dev` instead. To run an agent, configure a provider on the machine that runs the server. Start with a disposable Git project.

**Provider guides** · [Codex](./docs/user/providers-codex.md) · [Pi](./docs/user/providers-pi.md) · [ACP](./docs/user/providers-acp.md)

## A mission in practice

A **Mission** groups a goal, the tasks needed to reach it, and the checks that decide whether the work is ready. Imagine adding a CSV contact importer with one rule.

> Keep every contact, even when the phone number is blank.

```mermaid
flowchart LR
    M["Import contacts"] --> A["Parse CSV"]
    M --> B["Build preview"]
    A --> C["Check both together"]
    B --> C
    C --> D{"All contacts kept?"}
    D -->|No| E["Return finding to author"]
    E --> A
    D -->|Yes| F["Lead accepts revision"]
```

| Role | What happens |
| --- | --- |
| **Lead** | Assigns the parser and preview to separate Engineers. Integration waits for both tasks to be accepted. |
| **Engineer** | Works in a dedicated Git worktree and submits a commit for review. |
| **Reviewer** | Checks the submitted commit against a CSV with a blank phone number. One contact disappears. The Reviewer records the failing case and requests a change. |
| **Lead** | Routes the finding back to the original Engineer. After the Reviewer checks the fix, the Lead decides whether to accept the new commit. |

**Continuing a thread is optional.** If the provider can resume the original session and Dreaming can verify it, the Lead can request another AI turn in that thread. That turn may consume quota. Recording a revision alone does not start a turn.

## Built on open source

Dreaming adds Mission planning, task dependencies, assignments, and commit-specific review to an existing coding workspace. Here’s where the pieces come from.

| Project | How it fits |
| --- | --- |
| [T3 Code](https://github.com/pingdotgg/t3code) | The upstream workspace, conversation history, and agent runtime. |
| [Cockpit Tools](https://github.com/jlcodes99/cockpit-tools) | An optional, separately installed Windows app. Dreaming’s [desktop bridge](./apps/desktop/src/cockpit.ts) lists Codex accounts and cached quota windows and can open Cockpit for account management. |
| [OpenAI Codex](https://github.com/openai/codex) and [Pi](https://pi.dev) | Coding agents connected through the [Codex app-server client](./packages/effect-codex-app-server) and [Pi adapter](./packages/provider-pi). |
| [Agent Client Protocol](https://agentclientprotocol.com/) | A common interface for [other compatible agents](./packages/provider-acp). |
| [Git worktrees](https://git-scm.com/docs/git-worktree) | Separate working directories let agents edit the same repository in parallel. |

Seeing an account in Cockpit does **not** sign the workspace into that account. Sign in separately with your provider. Cached quota figures may lag behind actual usage.

The desktop app uses [Electron](https://www.electronjs.org/), the UI uses [React](https://react.dev/) and [TanStack Router](https://tanstack.com/router), and the server uses [Effect](https://effect.website/) and [SQLite](https://sqlite.org/).

## Inside the repo

| Start here | What to look for |
| --- | --- |
| [Workspace UI](./apps/web/src/components/workspace) | Mission planning, task status, and review controls |
| [Mission rules](./apps/server/src/slp/domain/missions) | Dependencies, evidence, and acceptance criteria |
| [Server integrations](./apps/server/src/slp/integrations) | Agent dispatch, account access, and worktrees |
| [Shared contracts](./packages/contracts/src/slp.ts) | Commands and data exchanged by the UI and server |
| [Review tests](./apps/server/src/slp/SlpMissionReview.integration.test.ts) | Examples of rejected submissions, revisions, and acceptance |

## How Dreaming is made

**All Dreaming-specific code is vibe-coded with AI.** I describe what I want, try the result, and decide what to keep. AI agents write the code, review changes, run tests, and work through failures. The upstream code and libraries are the work of their respective contributors.

Found a bug? [Open an issue](https://github.com/cocastsu-spec/Dreaming-harness/issues) with your OS, provider, the smallest steps that reproduce it, and what you expected. Remove credentials and private project data from logs before posting.

## License

[MIT](./LICENSE) · [Third-party notices](./third-party-licenses) · [Upstream trademark policy](./TRADEMARK.md)
