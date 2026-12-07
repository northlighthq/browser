# Security policy

## Reporting a vulnerability

Report security issues privately through GitHub's private vulnerability reporting:
open the repository's **Security** tab and choose **Report a vulnerability**. The
report is visible only to the maintainers until a fix is published.

Never report a security issue in a public issue, pull request or discussion.

Include what you can of:

- the browser version and commit (Settings, Advanced, Diagnostics shows both);
- the steps that reproduce the issue, and what an attacker gains;
- whether it needs a malicious page, a malicious plugin, another program running as
  the same user, or physical access.

## Scope

The threat model (`docs/security/threat-model.md`) says what the browser defends
against, and `docs/security/claims.md` lists every public security claim with the
test that backs it. Programs running as root or administrator are out of scope.

The browser is in alpha: only the latest pre-release is supported, and fixes go to
the `main` branch and the next pre-release.
