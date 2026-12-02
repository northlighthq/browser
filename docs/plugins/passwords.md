# Plugins: saved passwords through handles

Status: proposed design. Decision record: `docs/adr/0023-password-handles-for-plugins.md`.
Builds on saved passwords (`docs/adr/0014-saved-passwords.md`) and the vault
(`docs/adr/0008-vault.md`). Capability: `credentials.fill` (sensitive); a plugin that
lists it runs in a plugin host process of its own ([process-model](process-model.md),
section 1.1).

## 1. Rules carried over from saved passwords

- A login belongs to one exact origin (scheme, host, port); no subdomain or
  public-suffix matching; `https` only, except loopback.
- A login is filled only into a frame whose origin, and whose tab's top-level origin,
  equal the login's origin, re-checked in the renderer before filling.
- The password goes from the vault's thread to the browser process and in one process
  message to the renderer of that frame; it never passes through the UI page.
- Nothing is filled without a user action in the browser's own interface, which arms
  350 ms after it is on screen.
- Never in private tabs. Container logins come from the container's own store.

## 2. Handles

A plugin never receives a password, a user name or the list of sites with saved logins.
It receives **handles**: opaque strings (`cred_` and 128 random bits in base64url) that
the browser maps to a login.

Handle table (browser process, sealed with the plugin's sensitive grants under the
plugins keyring, [permissions](permissions.md), section 4.4):

| Field | Meaning |
|---|---|
| `handle` | The opaque string |
| `plugin`, `publisher_key` | Owner; another plugin, or the same id under another key, cannot use it |
| `provider`, `item` | Which credential provider and which of its items (`builtin` and the login id for saved passwords) |
| `origin` | The login's exact origin |
| `store` | Default store or container id |
| `ask` | `true` (default): every use asks; `false` after the user chose "don't ask again" |
| `created`, `last_used` | Times |

Handles survive a locked keyring (resolving one needs the keyring unlocked and returns
423 until then) and a key rotation (login ids do not change; the table is re-sealed with
the stores in the same two-phase rekey). A handle is revoked when its login or keyring
is deleted, the plugin is uninstalled, the grant is revoked, the plugin's publisher key
changes, or the user removes it in the settings.

## 3. Requests

| Request | Does | Answer |
|---|---|---|
| `credentials_pick { tab, field_ref?, gesture? }` | Asks the user to choose a saved login for the tab's current page and fill it | `{ handle, origin }`, or 403 (denied, out of scope, private tab), 404 (no login for that origin), 423 (locked; the browser offers to unlock), 499 (dismissed) |
| `credentials_fill { handle, tab, field_ref? }` | Fills the login behind the handle into the tab | `{ filled: true }`, or 403 (origin differs from the handle's, denied), 404 (revoked), 423, 499 |
| `credentials_list` | The plugin's own handles | `[{ handle, origin, last_used }]`, never user names |
| `credentials_forget { handle }` | Revokes one of its handles | |

Where they may be used: an agent tab of the plugin's active session
([automation](automation.md)), or the active tab during a gesture on the plugin's own
interface (a widget button "Sign in"). Nowhere else.

## 4. Flows

### 4.1 Pick

1. The browser checks the grant, the tab (not private, not a browser page, committed
   top-level origin is a secure origin), and the plugin's scope if the tab is an agent
   tab.
2. If the store's keyring is locked, the browser's unlock card appears, naming the
   plugin ("Agent wants to use a saved password on shop.example").
3. With `field_ref`, the browser focuses that field through the agent's DevTools
   session; otherwise it uses the field the page has focused. The login script reports
   the field as it does for a user's focus (ADR 0014, "Fill").
4. The browser shows its own card, anchored to the field like the login dropdown:
   "<plugin> wants to sign you in to shop.example", the saved user names for that exact
   origin, and Deny. Armed 350 ms after it is drawn.
5. The user picks a user name: the browser fills it through the existing fill path and
   creates (or reuses) the handle for that plugin and login. The plugin receives the
   handle and the origin, not the user name.

### 4.2 Fill with a handle

1. Checks as in 4.1, plus: the tab's committed top-level origin equals the handle's
   origin exactly; the handle belongs to the plugin and its key.
2. If `ask` is on (default): a card "Sign in to shop.example as alice@example.org for
   <plugin>?" (Allow, Deny), armed 350 ms. The user sees the user name; the plugin does
   not.
3. The browser fills through the existing path. The audit log records the plugin, the
   origin and the handle (never the user name or password), and the agent indicator
   shows "Signed in to shop.example with a saved password".

### 4.3 Not asking again

From the card, "Don't ask again for <plugin> on shop.example as alice" opens a
hold-to-confirm sheet; on confirm, that handle's `ask` becomes `false`. Fills then
happen without a card but always with the indicator message and the audit entry. The
setting is listed and reversible in "Passwords & keys", "Plugins with access".

### 4.4 Around the fill

- After a fill, the snapshot hides the field values (as for every password field) and
  `automation_type` into password fields stays refused.
- A sign-up or password change in an agent tab produces the usual save card for the
  user; the agent cannot answer it.
- Generated passwords ("Use a strong password") are offered to the user, not to the
  plugin.

## 5. Credential providers

The browser resolves handles through providers in the browser process:

```rust
/// A source of logins the browser can fill. Implementations run on their own worker
/// thread (the vault's thread for the built-in store), never on CEF's UI or IO thread.
trait CredentialProvider {
    fn id(&self) -> ProviderId;
    /// Logins for exactly this origin in this store, for the browser's own picker.
    fn candidates(&self, origin: &Origin, store: &StoreId) -> Result<Vec<Candidate>, ProviderError>;
    /// The secret for one item, only for a fill the browser already authorised.
    fn resolve(&self, item: &ItemId, origin: &Origin) -> Result<SecretLogin, ProviderError>;
}
```

- `Candidate` carries the item id and the user name for display to the user only.
  `SecretLogin` zeroes itself on drop and prints `[redacted]`.
- The browser filters every provider's candidates by exact origin itself, whatever the
  provider's own matching rules (many match by domain).
- `builtin` is the vault-backed store of ADR 0014. 1Password, Bitwarden and Vaultwarden
  integrations are later providers, built into the browser (through their command-line
  tools or official libraries in a helper process, like `sealer`, to keep their
  dependencies out of the browser executable); each needs its own decision record.
  Their unlock prompts are theirs or the browser's, never a plugin's.
- Plugins can be providers only with the sensitive capability `credentials.provide`
  (`docs/adr/0034-system-capabilities-brokered-by-the-browser.md`), which revises
  ADR 0023 on this point: the plugin's entries appear in the browser's own dropdown,
  attributed; the plugin learns an origin only when the user opens the dropdown there;
  the browser fills; the secret passes from the plugin once per fill and is never
  stored. The plugin never fills, never sees other providers' entries, and its user
  names are checked as untrusted text. A Bitwarden or Vaultwarden client plugin (over
  `net:user`) and 1Password through its `op` tool as a declared program are the
  intended uses; built-in integrations remain possible.
- Handles name their provider, so a plugin's handle keeps working when the user moves
  logins only if the provider stays the same; moving a login to another provider
  revokes its handles.

## 6. Threats

| Threat | Mitigation | Residual |
|---|---|---|
| Plugin reads a password | It never receives one; snapshots hide values; typing into and reading password fields refused | Screenshots show masked fields only; a page the plugin's agent controls could echo the password into visible text (a hostile page can do that for the user too) |
| Plugin learns which sites have logins | Pick shows the list to the user only; 404 is answered only for the tab's own origin | A plugin can probe one origin per gesture or agent step |
| Plugin fills a login on the wrong site | Exact origin of the committed top frame and the filling frame, checked in the browser and the renderer | |
| Plugin fills without the user knowing | Card on every use by default; with "don't ask again", indicator message and audit entry | Chosen by the user through hold-to-confirm |
| Plugin replays a stolen handle of another plugin | Handles bound to plugin id and publisher key; plugins with `credentials.fill` run in hosts of their own, so no other plugin's escape reaches their memory or can send requests as them ([threat-model](threat-model.md), section 4) | |
| Same-user malware grants itself handles | Handle table sealed under the keyring | |

## 7. Tests

- unit: handle generation (length, alphabet, uniqueness over many draws); table lookups
  refuse another plugin, another key, a revoked handle; origin comparison with hostile
  input (trailing dot, case, IDN, ports, `http` versus `https`);
- unit: revocation on every listed trigger; a rekey keeps handles resolvable;
- e2e (fixture login page on loopback, throwaway profile): `credentials_pick` shows the
  card; choosing fills the fixture form and the plugin receives only the handle (fixture
  plugin records every delivery; the test searches them for the password and user
  name); `credentials_fill` on another origin fails with 403 and fills nothing; a
  private tab fails; the card ignores a click within 350 ms; the password appears in no
  log line, event, delivery or audit entry.
