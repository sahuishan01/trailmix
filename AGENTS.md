# Working on Trailmix

## Releases and release notes (every build)

Every push to `main` publishes a build, and the app shows "What's new" once after each update.
That only works if the notes are kept up to date:

1. **Every user-visible change adds or extends a section** at the top of
   `crates/trailmix-app/release-notes.md`, in the form `## Build N — Title` with `- ` bullets.
2. **`N` is the notes' own counter, not the CI run number.** Take the highest `N` in the file.
   If that section has already been pushed (its build is released), start a new section `N+1`;
   never keep adding bullets to a section that shipped, or users who saw it will never see them.
3. The app stores the newest section number the user has seen (`last_seen_notes`) and opens the
   window when the file holds a higher one, so a new section is all it takes. Do not compare
   against the build number.
4. The newest section also becomes the GitHub release body (see `.github/workflows/release.yml`).
5. Releases stay pre-releases (`v0.0.1-build.N`); do not edit existing GitHub releases by hand.

## Before every push

```
cargo fmt --all && cargo clippy --workspace --all-targets -q -- -D warnings && cargo test -q --workspace
```

Tests leave `/tmp/trailmix-demo-*` folders; delete them (`rm -rf /tmp/trailmix-demo-*`) to save disk.
