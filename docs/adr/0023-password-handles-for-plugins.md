# 0023. Saved passwords for plugins through opaque handles

Status: Proposed
Date: 2026-11-30

Security-sensitive: lets plugin code cause saved passwords to be filled. Needs review by
both maintainers.

## Context

The product owner decided that using saved passwords is a separate sensitive permission;
that even then every use needs the user's interaction and authorization by default; that
a plugin never receives a password, only an opaque handle the browser resolves when it
fills a field on the exact matching site; and that built-in 1Password, Bitwarden and
Vaultwarden integrations must later fit the same handle model.

Saved passwords (ADR 0014) already define exact-origin logins, a fill path from the
vault's thread to the filling frame's renderer that never passes through the UI page, a
browser-drawn dropdown armed 350 ms after it appears, and no use in private tabs.
Agent plugins act through the automation API (`docs/adr/0021-automation-api-for-agent-plugins.md`),
which hides password values and refuses typing into password fields.

## Decision

Plugins holding `credentials.fill` get two operations: **pick**, which shows the user
the browser's own login picker for the tab's exact origin and, after the user chooses,
fills and returns a handle; and **fill with a handle**, which fills the handle's login
only when the tab's committed origin equals the handle's, after a browser-drawn card
(default) or, if the user turned asking off for that handle by hold-to-confirm, with an
indicator message. Both reuse ADR 0014's fill path and arming delay, work only in the
plugin's agent tabs or the active tab during a gesture on the plugin's interface, and
are audited.

- Handles are 128-bit random strings bound to the plugin id and publisher key, kept in
  a table sealed under the plugins keyring, and name a credential provider and item.
- Plugins never see user names, passwords or which sites have logins.
- Credential providers are a browser-process trait with exact-origin filtering done by
  the browser; the vault-backed store is the first; external password managers are
  later providers in helper processes, each with its own decision record. Plugins
  cannot be providers.

Details: `docs/plugins/passwords.md`.

## Consequences

- Agents can sign in without ever holding a password, so a leaking or malicious plugin
  cannot exfiltrate one through its network grants.
- Every fill costs the user a click by default; users who turn asking off per handle
  accept fills they see only in the indicator and the audit log.
- A plugin can learn, one origin at a time, whether the user has a login there (pick
  answers 404), only on tabs it may act on.
- A compromised plugin host could use another loaded plugin's handles, still only on
  the handle's exact site and through the same cards.
- External password managers depend on their tools' behaviour (matching, unlocking);
  the browser's own origin filter keeps the exact-origin rule regardless.
- Revisit if CEF exposes isolated worlds (the login script would move there), if
  providers need cross-origin sign-in frames, or if users need plugins to read user
  names (for example to choose accounts) and accept the privacy cost.
