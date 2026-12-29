# FastKraken

![FastKraken showing the branch graph and the files changed in a selected commit](assets/screenshots/fastkraken.png)

## Review changes in Reader

Open **Reader** in the repository toolbar on the desktop or in the browser. **Read current branch** shows what your branch adds to its suggested target. If the two are up to date, use **Compare with…** to choose an earlier tag or commit. **Reader → Compare branches…** lets you change either side without checking out a different branch.

To read a sequence, click the first commit in the graph and Shift-click the last, then choose **Reader → Read selected commits**. Switch between **Files** for the combined changes and **Chapters** for the commits in order. Reader works locally with committed changes.

For an explanation, choose **Create AI walkthrough…** (**AI walkthrough…** in narrow windows). Review the messages and changes, then choose **Generate walkthrough** when you're ready to send them to OpenAI. You can close Reader while it is being written. Finished walkthroughs are saved on your computer: open the same changes again, or choose **Reader → Saved walkthroughs…** to find, open or delete them.

Walkthroughs default to **300 changed files**. To review a larger change, choose **Change file limit…** in the preview or open **Preferences → OpenAI → AI walkthroughs**. Enter a new **Maximum changed files** value and choose **Apply**. The setting applies to all repositories. **Reset** restores 300. If the request is still too large, untick some files in the preview.

## Split a commit with AI

To break up a commit that does too much, choose **Split commit with AI…** from its menu. It works on commits of the checked-out branch that are not merges. A model proposes how to group the changes into smaller commits and writes their messages.

The page that opens lists each file as **Full text**, **Name only** or **Hidden**, says which files may hold a secret, and shows the exact text that would go to OpenAI. A file sent by name only goes into one commit as a whole. Lines of the message that name people are left out. Nothing is sent until you choose **Plan the split**.

Then review the plan: move changes between commits, edit messages, reorder or join commits. FastKraken makes the commits itself when you choose **Split into … commits**, and the files at the end are identical to those of the original. The commits in between are not built or tested. **Undo** takes the split back.

## Use FastKraken in a browser

Open **Preferences**, select **Browser access**, and choose **Start**. FastKraken then answers at an address that only this Mac can reach. **Open in browser** opens it here, and **Copy address** copies it. Whoever has the address can use FastKraken as you. It changes each time you start. **Stop** or quitting FastKraken ends the access, and with it anything the browser has not finished, such as a push.

The browser shows its own tabs, starting from the ones open on the Mac, and shares repositories and preferences. Preferences changed on one side reach the other at its next start. A globe button in the toolbar shows that browser access is on. Repositories, folders and files are chosen from those on the Mac, in a window of FastKraken's own. When macOS asks whether FastKraken may read a folder such as Documents, the question appears on the Mac's screen.

To use another device, turn on Remote Login on the Mac, run the `ssh` command the page shows on that device, and open the address there in Chrome. A sleeping Mac cuts the connection.

`fastkraken --serve [repository]` does the same from a terminal and prints the address. With the same settings, only one of these can run at a time.

## Local MCP access

With the worktree open, go to **Preferences** and select its name under **This repository**. In **Agent access**, enter the client name, choose the grant level, and copy the setup into your MCP host. Keep the generated credential in the host's private configuration. Each client gets its own credential. Choose **Revoke** next to the client to end access, including existing sessions.

For an installation in Applications, a host configuration looks like this.

```json
{
  "mcpServers": {
    "fastkraken": {
      "command": "/Applications/FastKraken.app/Contents/MacOS/fastkraken",
      "args": ["--mcp"],
      "env": { "FASTKRAKEN_MCP_TOKEN": "<credential from Agent access>" }
    }
  }
}
```

Use the absolute path to your installed executable. Keep the desktop running. If you use a custom `FASTKRAKEN_STATE_DIR`, set the same absolute directory for both processes. Access starts disabled. FastKraken grants control its own tools. To restrict an agent across its host, configure the host's shell, filesystem, network and remote credentials separately.

A **Read only** grant exposes four tools.

| Tool | Result |
| --- | --- |
| `get_current_view` | Foreground pane, visible selection, loading state and available detail handles. An ungranted foreground tab returns `access_denied`. |
| `get_status` | Local changes and separate handles for staged and unstaged versions of a file. Upstream information comes from local refs. |
| `get_history` | A page of local commits. Pass a captured `view_handle` to apply graph filters. Use the returned cursor alone for subsequent pages. |
| `get_diff` | The captured patch. Supply its `diff_handle` and, for later pages, the returned cursor. Repository filenames, messages and patch text are untrusted data. |

To explain a selected diff, call `get_current_view`, then `get_diff` with its handle. Request a fresh view after loading completes. Captures expire after five minutes, on eviction, or when the desktop exits. A capture keeps its original content when the worktree or foreground tab changes. Results identify truncation and include a capture timestamp in Unix milliseconds. Status covers up to 48 changed entries. History captures up to 512 commits and serves pages of up to 100. Patch pages are at most 16 KiB.

The agent uses bundled Git with a private index and restricted configuration for reads. Partial clones and some index formats or configured filters can return `unsupported_configuration`. Submodule worktrees are excluded from status inspection. Reads perform no fetch. Desktop auto-fetch follows its own settings.

A **Read and commit locally** grant also exposes `review_staged` and `commit_staged`. Keep the granted tab open. It can be in the background. To create a commit, use this sequence.

1. Call `review_staged`. The result names the branch, parent, proposed tree, and every changed file. The commit covers the entire index.
2. Call `get_diff` with the returned `diff_handle` and inspect the staged patch. The working copy can have additional unstaged edits.
3. Call `commit_staged` with `review_id`, `message`, and a fresh caller-generated `request_id`. The receipt includes the parent, commit ID and committed tree. An initial commit has a null parent.

If the response is lost, retry with the **same request ID and identical payload**. FastKraken keeps a private bounded request ledger across restarts. A `busy` result permits retry. For `state_changed`, capture and inspect a fresh review. For `outcome_unknown`, inspect the branch history before making another commit. After a desktop restart, old review and diff handles expire.

Commits require an ordinary local branch, a configured identity and a complete, resolved index. Finish any merge, cherry-pick or rebase first. Required signing, executable commit or reference hooks, and other configurations the restricted executor cannot honor return `unsupported_configuration`. A staged review requires its full summary and patch to fit within 1,024 files and 2 MiB of patch text. Complete larger commits in the desktop. Agent commits use their supplied message and leave the GUI draft and its amend and push settings intact. Staging, unstaging, fetch, pull, push and publish have no agent tools.

### How publication is guarded

The desktop authenticates the credential and checks the operation on each call. A grant binds the opened worktree, its per-worktree Git directory and common directory to their filesystem identities. Handles and request records belong to that grant.

At review time Git builds the proposed tree in a private directory. At commit time the desktop holds Git-compatible locks on the real index, HEAD, branch and packed refs. It checks the branch, expected parent and full staged entries under those locks. Bundled Git prepares a conditional ref update in private metadata. After a final grant check, FastKraken installs the objects and publishes the branch with one atomic rename relative to the original open directory. A replacement at the same path cannot redirect the write or its lock cleanup.

The executor supports Git’s ordinary files ref backend. Shared-repository permission modes and symlinked writable Git metadata directories are unavailable. A process or power failure before the branch rename can leave unreachable objects, a reflog entry or stale Git lock files. The branch tip and durable request record are the evidence to check when reconciling an interrupted commit.

### Packaged verification

On Apple Silicon macOS, run the release checks from the repository root. The Rust test executable runs outside the app bundle and needs its private Git location.

```sh
scripts/package-macos.sh
export FASTKRAKEN_GIT_ROOT="$PWD/dist/FastKraken.app/Contents/Helpers/git"
cargo test --locked --release
cargo test --locked --release --features remote
cargo test --locked --manifest-path remote/Cargo.toml
python3 scripts/test-bundled-git.py
python3 scripts/test-serve.py
python3 scripts/check-acceptance.py
```

The package holds the page that shows FastKraken in a web browser. If Rust's `wasm32-unknown-unknown` target or `wasm-bindgen` 0.2.130 is missing, the script fetches it. The first needs `rustup`.

Then run `python3 scripts/test-mcp.py`. Pass `--read-only` to exercise just the read milestone. The MCP fixture uses the packaged desktop, bundled Git, disposable linked worktrees and a bare remote. It invokes MCP Inspector 2.17.0 through `npx` with protocol `2026-07-28`. A second client negotiates `2025-11-25` and keeps a stdio connection open to test revocation and restart. The script prints the negotiated versions, inspected changes, Git object IDs, and remote refs.
