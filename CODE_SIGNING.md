# Code signing policy

> **Status:** signing through the SignPath Foundation has been requested.
> Until it is approved, releases are not signed; this page describes how they
> will be once it is.

Free code signing provided by [SignPath.io](https://about.signpath.io),
certificate by [SignPath Foundation](https://signpath.org).

## What is signed

Only release builds of this repository's own executables: `glint.exe`,
`uninstall.exe`, `glint-ramd.exe` and the installer `Glint-Setup.exe`. They
are built from a tagged commit of `main` by GitHub Actions
(`.github/workflows/release.yml`) on GitHub-hosted runners, never on a
personal machine. The PawnIO module bundled for RAM lighting is a third-party
file, signed by its own publisher, checked against a pinned SHA-256 and not
re-signed.

## Team roles

| Role | Members |
|---|---|
| Committers and reviewers | [akeusel](https://github.com/akeusel) |
| Approvers (approve each signing request) | [akeusel](https://github.com/akeusel) |

Every release is approved manually before it is signed.

## Privacy policy

This program will not transfer any information to other networked systems.
Glint has no network code at all: no telemetry, no update check, no account.
The only network access is the optional "Get PawnIO" button of the installer,
which starts Windows' own package manager (winget) in a visible window, at the
user's request, to install the PawnIO driver from its publisher.
