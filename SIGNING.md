# Code Signing Policy

## Signing Status

Free code signing is planned/applied for via **SignPath Foundation** ([signpath.org](https://signpath.org)). Releases generated before approval remain unsigned on GitHub Releases.

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org) *(once active)*.

## Scope & Build Pipeline

- Only release binaries built transparently from this public repository (`Eureka-o/SolarSwitch`) on **GitHub-hosted Actions runners** (`.github/workflows/build.yml`) are eligible for signing:
  - `SolarSwitch.exe`
  - `SolarSwitch-Setup.exe`
  - `SHA256SUMS.txt`
- Every signed production release requires manual approval by a project maintainer before publishing.
- Software settings remain local (`config.json` / `state.json`), include no telemetry, and ship with a built-in NSIS uninstaller.

## Team Roles

| GitHub User | Roles |
| --- | --- |
| `Eureka-o` | Maintainer, Committer, Reviewer, Approver |

Changes submitted by external contributors are reviewed by a maintainer before merging and signing.
