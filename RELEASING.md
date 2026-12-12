# Releasing

A release is built by GitHub Actions from a tag, lands as a draft, is tested from that
draft on both systems, and is then published by hand. What goes public is exactly
what was tested.

## Version names

| Tag | Meaning |
| --- | --- |
| `v0.2.0` | A full release. Once published it is the "latest". |
| `v0.2.0-rc1` | A release candidate: a test version meant for the public. Once published it shows as a pre-release and "latest" stays where it was. |

There is no separate name for internal test builds. Every release is internal while it
is a draft.

## Steps

1. **Set the version.** Change `version` in `Cargo.toml`, build once so `Cargo.lock`
   follows, and commit.

2. **Check the commit.** Everyday pushes to `main` are not built. This builds, tests
   and packages the commit on Windows and macOS:

   ```sh
   git push origin main:release
   ```

   Wait for the CI run on the `release` branch to pass.

3. **Tag the same commit.**

   ```sh
   git tag -a v0.2.0 -m v0.2.0
   git push origin v0.2.0
   ```

   The Release workflow builds both systems, signs and notarizes the macOS files, and
   creates a draft release with five files: the Windows installer and zip, and the
   macOS installer, disk image and zip.

4. **Test the draft.** A draft has no public address; the scripts fetch it through
   `gh`, which must be signed in to an account with access to the repository
   (`gh auth status`). Each script removes what is installed, runs the installer and
   reports what it finds. Each asks for administrator approval.

   ```sh
   sh packaging/macos/test-install.sh 0.2.0
   ```

   ```powershell
   pwsh packaging\windows\test-install.ps1 -Version 0.2.0
   ```

5. **Publish.**

   ```sh
   gh release edit v0.2.0 --draft=false
   ```

Publishing a full release is what the apps notice: once a day they ask GitHub for the
latest release and offer it to anyone on an older version. A pre-release is never
offered. The apps pick their download by file name and check it against the SHA-256
that GitHub lists for it, so keep the five file names as they are.

If the test fails, delete the draft and the tag, fix the problem, and tag again. A
draft was never public, so its version number can be used again. A version number
that was published is not used again: fix it in the next one.

```sh
gh release delete v0.2.0 --cleanup-tag --yes
```

## Related

- Signing and notarizing on macOS, and the repository secrets it needs:
  [packaging/macos/SIGNING.md](packaging/macos/SIGNING.md).
- The audio driver that the macOS installer carries: [driver/README.md](driver/README.md).
