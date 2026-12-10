# Retired Upstream Workflows (Inactive Reference Only)

This directory archives inherited GitHub Actions workflows from upstream
[`25Dark25/ObsLite`](https://github.com/25Dark25/ObsLite) that build, test, package, or publish
Windows, Linux, or the upstream website:

- `ci.yml` — Windows & Linux CI matrix, WiX MSI installer build/test, Linux Flatpak build/test
- `release-build.yml` — Windows & Linux release builds
- `pages.yml` — Upstream GitHub Pages website deployment

Because GitHub Actions only executes workflows located directly under `.github/workflows/`, moving
these files here retires all Windows/Linux/upstream-site execution paths (including `push`,
`pull_request`, and `workflow_dispatch`) while preserving the definitions as read-only upstream
references.

All Windows/Linux source code (`src/win/`, `src/linux/`, `installer/`, `packaging/flatpak/`) and
shared modules remain intact in this fork to preserve long-term upstream synchronization
compatibility. Active CI/CD in `ObsLite-mac` runs exclusively for macOS via
`../workflows/macos.yml` and `../workflows/macos-release.yml`.
