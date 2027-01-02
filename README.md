<p align="center">
  <img src="assets/gray-logo.svg" alt="gray" width="96">
</p>
<h1 align="center">gray-cursor-sub</h1>
<p align="center">Run Gray turns and tools through Grok Build, which Cursor became.</p>

Gray shows this plugin as **Grok Build**. Cursor and Grok Build are one product
since November 30, 2026, so they are one entry here too. Sign in with
`grok login`; a login in the older `cursor-agent` keeps working.

## Native Cursor SDK

The `cursor` provider uses the public Cursor SDK for API-key authentication
(`cursor-api-key`). It discovers models through the SDK and uses a local agent
session for follow-up turns. Gray attachments are sent as native images, and
SDK tool callbacks go back to Gray for execution. Cursor's built-in shell, file,
and subagent tools are not exposed. Disconnecting a running turn cancels it.

1. Install and enable the Gray plugin. For the SDK path, use Node.js 22.13 or later.
2. From the plugin directory containing `package.json`, run `npm ci`. If the
   directory is not writable, copy the package manifests to a directory you
   control, run `npm ci` there, and set `GRAY_CURSOR_SUB_SDK_ROOT` to that directory.
   The plugin does not install Node.js or the SDK for you.
3. Set `CURSOR_API_KEY` in Gray's environment or select the existing Cursor API
   key auth method and supply a Cursor API key to Gray. Gray-supplied keys are
   cached in `GRAY_CURSOR_SUB_CACHE` so the credential-free chat RPC can reach
   them. The cache is created with mode `0600` on Unix. Environment keys take
   precedence for chat. Restart the sidecar after changing the runtime location.

The provider and auth method IDs are unchanged. Gray's `auto` model maps to the
SDK's `default`. Model overrides such as `model[effort=high,fast=false]` use the
SDK's catalog parameters and variants when available.

## Logins

With no accounts added, the plugin uses the computer's own logins. `grok`
serves when it is signed in, and a `cursor-agent` from before the rename is
listed next to it as `cursor`. Pin one with `account use`. A turn never moves
from one of the two tools to the other by itself. A `cursor-agent` command that
Grok Build installed is the same tool as `grok` and is not listed twice.

What is left of a plan comes from `grok usage --json`, which needs Grok Build 2
(`grok update --channel unified`). The older `cursor-agent` names the plan but
not what is left of it, so that login shows no usage.

API-key setups with only the older CLI installed keep working, as do setups that
use its `CURSOR_API_ENDPOINT` override. SDK request failures are not retried
through the CLI. An explicitly set SDK runtime location must work; it does not
silently fall back when missing.

Use `/grok status` to check what is signed in. Each added account has its own
credential home.

```sh
gray cursor account add <label>          # Sign in to a new home.
gray cursor account add --home <d> <l>    # Adopt an existing home.
gray cursor account list|use|remove|status|usage
```

The pool lives in `$GRAY_HOME/cursor-sub/accounts.json`. It picks the first
available account (`fill_first`), or the least-used one when configured with
`least_used`. `account use` pins an account when available. A 401 or 429 can cool
that account and move the turn to the next one of the same tool; other errors do
not cool it.

## Environment

| Variable | Default | Meaning |
| --- | --- | --- |
| `CURSOR_API_KEY` | unset | Cursor API key for `cursor-api-key`. |
| `GRAY_CURSOR_SUB_SDK_ROOT` | Plugin directory | Directory containing `node_modules/@cursor/sdk`. |
| `GRAY_CURSOR_SUB_NODE` | `node` on `PATH` | Node executable override. |
| `GRAY_GROK_SUB_COMMAND` | `grok` on `PATH` | Grok Build executable override. |
| `GRAY_CURSOR_SUB_COMMAND` | `cursor-agent` on `PATH` | Older Cursor CLI executable override. |
| `CURSOR_API_ENDPOINT` | unset | Custom CLI endpoint; selects CLI compatibility transport. |
| `GRAY_CURSOR_SUB_MODE` | `agent` | `agent` or `plan`; `ask` is supported by the CLI. SDK mode always restricts execution to Gray's tools. |
| `GRAY_CURSOR_SUB_PERMISSION` | unset | CLI only. `auto` / `auto-review` passes `--auto-review`; `full-access` / `force` passes `--force`. |
| `GRAY_CURSOR_SUB_CACHE` | `~/.cursor-sub.json` | Cache for an API key supplied through Gray. |

## License

MIT — see [LICENSE](LICENSE). The separately installed Cursor SDK is subject
to Cursor's terms.
