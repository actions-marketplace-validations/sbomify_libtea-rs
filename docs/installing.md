# Installing and verifying the `libtea` CLI

> **Status.** Releases are published on GitHub Releases (0.1.0 was the first;
> 0.1.1 to 0.1.8 and 0.2.0 to 0.2.3 follow it). This page describes what `.github/workflows/release.yml`
> produces. The verification commands below were run against each release from
> 0.1.0 to 0.2.0 with gh 2.103.3, and against the 0.2.1, 0.2.2 and 0.2.3
> `aarch64-apple-darwin` archives. For 0.2.3 every file was also checked with
> `--bundle libtea-0.2.3.sigstore.json`, and the same bundle was rejected with
> `--source-ref refs/tags/v0.2.2`. After the repository moved to
> `sbomify/libtea-rs`, the 0.x commands below (`--owner Mehrn0ush`) were run
> with gh 2.106.0 against the 0.1.5 and 0.2.3 archives.

`libtea` is distributed as a GitHub release. From 0.2.0 it
is also on crates.io as `libtea-cli`, which has no checksum file or attestation
(see "From crates.io" below). Each GitHub release carries, for version `X.Y.Z`:

| File | Contents |
| --- | --- |
| `libtea-X.Y.Z-<target>.tar.gz` / `.zip` | the binary, `LICENSE`, `README.md` |
| `libtea-X.Y.Z.cdx.json` | CycloneDX 1.5 SBOM of the CLI's dependency tree |
| `SHA256SUMS` | SHA-256 of every file above |
| `libtea-X.Y.Z.sigstore.json` | the build-provenance attestation as a Sigstore bundle (from 0.2.3) |
| `libtea-X.Y.Z.intoto.jsonl` | the same attestation's signed in-toto statement (DSSE envelope), one line (from 0.2.3) |

Targets: `x86_64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`,
`aarch64-unknown-linux-gnu`, `aarch64-unknown-linux-musl`,
`x86_64-apple-darwin`, `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`
(`.zip`). The macOS x86_64 binary is cross-compiled and is not run by the
release smoke test.

**Linux: gnu or musl.** The gnu archives are built on `ubuntu-24.04` and link
the system glibc. Measured on the v0.1.0 archives, both gnu archives need
**glibc 2.34 or newer** (the highest `GLIBC_x.y` version they reference is
2.34; found by scanning the binary's version strings, as `readelf` was not
available). That covers Ubuntu 22.04 and later, Debian 12 and later, and
RHEL 9 and later; it does not cover Ubuntu 20.04, Debian 11 or RHEL 8. The musl
archives are statically linked and are the portable choice: use them on older
distributions, on Alpine, and in minimal containers. The baseline is the runner
image named in `release.yml`; a later release may raise it and will say so in
the changelog.

Every file is also covered by a GitHub build-provenance attestation. From
0.2.3 the attestation is also attached to the release, so
it can be checked without fetching it from GitHub (below). The two attestation
files are not listed in `SHA256SUMS`; the attestation signs `SHA256SUMS` and
every file listed in it. A release
is created as a **draft** by the workflow and published by a maintainer by hand
after checking it; only published releases are meant for installation.

## Verify, then install

The repository moved from `Mehrn0ush/libtea-rs` to `sbomify/libtea-rs` after
0.2.3, so which repository signed depends on the version:

| Versions | Signed by (`--signer-workflow`) | Attestation lookup |
| --- | --- | --- |
| CalVer (`YY.MM.MICRO`, for example `26.12.0`) | `sbomify/libtea-rs/.github/workflows/release.yml` | `--repo sbomify/libtea-rs` |
| 0.1.0 to 0.2.3 | `Mehrn0ush/libtea-rs/.github/workflows/release.yml` | `--owner Mehrn0ush` |

The 0.x attestations were made before the move: their certificates name
`Mehrn0ush/libtea-rs`, and GitHub lists them under the `Mehrn0ush` account, so
a lookup with `--repo` (either name) finds nothing. The release files of every
version are downloaded from `sbomify/libtea-rs`; the old URLs redirect there.

For a CalVer release:

```sh
VERSION=X.Y.Z
TARGET=x86_64-unknown-linux-gnu
BASE=https://github.com/sbomify/libtea-rs/releases/download/v$VERSION
curl -fLO "$BASE/libtea-$VERSION-$TARGET.tar.gz"
curl -fLO "$BASE/SHA256SUMS"

# 1. The download is the file that was released (corruption, truncation).
sha256sum --check --ignore-missing SHA256SUMS      # macOS: shasum -a 256 -c
# 2. The file was produced by this repository's release workflow, for this tag.
gh attestation verify "libtea-$VERSION-$TARGET.tar.gz" \
  --repo sbomify/libtea-rs \
  --signer-workflow sbomify/libtea-rs/.github/workflows/release.yml \
  --source-ref "refs/tags/v$VERSION"

tar -xzf "libtea-$VERSION-$TARGET.tar.gz"
install -m 0755 "libtea-$VERSION-$TARGET/libtea" ~/.local/bin/libtea
libtea --version
```

`libtea --version` prints `libtea X.Y.Z`; it should show the version you downloaded.

For 0.1.0 to 0.2.3, step 2 is:

```sh
gh attestation verify "libtea-$VERSION-$TARGET.tar.gz" \
  --owner Mehrn0ush \
  --signer-workflow Mehrn0ush/libtea-rs/.github/workflows/release.yml \
  --source-ref "refs/tags/v$VERSION"
```

`--owner` only says where to look up the attestation and checks the owner in
the certificate; `--signer-workflow` still pins the repository and the
workflow that signed, and `--source-ref` the tag.

These flags match names, and a name can be taken again: someone who recreated
an account or repository under the old name could pass them. The certificate
also carries the repository's numeric ID, which does not change with a rename
or a transfer and is never reused. For either identity, check it: rerun step 2
with `--format json` and print the ID and the commit from the certificate
(not from the provenance statement, which the workflow writes):

```sh
gh attestation verify "libtea-$VERSION-$TARGET.tar.gz" \
  --repo sbomify/libtea-rs \
  --signer-workflow sbomify/libtea-rs/.github/workflows/release.yml \
  --source-ref "refs/tags/v$VERSION" \
  --format json \
  --jq '.[].verificationResult.signature.certificate | [.sourceRepositoryIdentifier, .sourceRepositoryDigest] | @tsv'
```

(For 0.x, the flags are the `--owner Mehrn0ush` ones above.) Every line must
start with `1413287955`, the ID of `sbomify/libtea-rs`, which it kept from
`Mehrn0ush/libtea-rs`. The second column is the commit the release was built
from. For 0.x releases it must be the commit of the tag:

| Version | Commit |
| --- | --- |
| 0.1.0 | `42d04f8e7c3e4163aa41e07fe249eae651b06d2e` |
| 0.1.1 | `1a3538f8e0ff8e6c7f74f2edd623b31e98ccc248` |
| 0.1.2 | `9c77bed5585c300f7e84984cb49fba1937cc9d55` |
| 0.1.3 | `cef847ae48f8eab385692647e9ae4d622d784ffb` |
| 0.1.4 | `bcc9c7383b9a339ea9e5c31c689f17aadf315cde` |
| 0.1.5 | `e5b19d364f3c2a409c8ffc2fb16e696c180ef892` |
| 0.1.6 | `35eaf5033c3b903947c271fc7c692228f991bc34` |
| 0.1.7 | `aa185288bc73180f4d02c5ee375148c61f9a89e4` |
| 0.1.8 | `fce7a0150f9dd4f6eaeba28727651776e132258d` |
| 0.2.0 | `6f7499db0ff1b540f3cf8aca444d31f96746ecd6` |
| 0.2.1 | `4748a323db9effcb0529c8931781b6857d75afce` |
| 0.2.2 | `4d3873fa8aaf21364c037de1659c37abda2aa9c0` |
| 0.2.3 | `17a972f5f2066539ee67a514e2625d0b8ad9b5d3` |

There are no other 0.x releases; treat any other 0.x version as not genuine.
The GitHub Action makes both checks for you. This check was run with gh
2.106.0 against the 0.1.5 and 0.2.3 archives.

The `gh attestation verify` command above was verified with gh 2.103.3 and needs
a `gh` that has `--source-ref`. With an older `gh`, check the signing workflow
and tag with `--cert-identity` instead (it cannot be combined with
`--signer-workflow`, so use one or the other):

```sh
gh attestation verify "libtea-$VERSION-$TARGET.tar.gz" \
  --repo sbomify/libtea-rs \
  --cert-identity "https://github.com/sbomify/libtea-rs/.github/workflows/release.yml@refs/tags/v$VERSION"
```

For 0.x, use `--owner Mehrn0ush` and
`https://github.com/Mehrn0ush/libtea-rs/.github/workflows/release.yml@refs/tags/v$VERSION`.

From 0.2.3, the same check works with the attestation
attached to the release instead of the one GitHub stores (for example where
only the release files were mirrored). `gh` still needs network access for
Sigstore's trusted root:

```sh
curl -fLO "$BASE/libtea-$VERSION.sigstore.json"
gh attestation verify "libtea-$VERSION-$TARGET.tar.gz" \
  --repo sbomify/libtea-rs \
  --bundle "libtea-$VERSION.sigstore.json" \
  --signer-workflow sbomify/libtea-rs/.github/workflows/release.yml \
  --source-ref "refs/tags/v$VERSION"
```

For 0.2.3, replace both `sbomify` names with `Mehrn0ush`: with `--bundle`,
`--repo Mehrn0ush/libtea-rs` checks the certificate and looks nothing up.

The `.intoto.jsonl` file holds the same signed statement for tools that read
in-toto envelopes, such as OpenSSF Scorecard; `gh` uses the `.sigstore.json`.

On macOS, a binary downloaded through a browser may be quarantined and refused
at first run. After verifying it, remove the flag with
`xattr -d com.apple.quarantine <file>`. Files fetched with `curl` as above are
not quarantined.

On Windows, download the `.zip`, check it with
`(Get-FileHash .\libtea-X.Y.Z-x86_64-pc-windows-msvc.zip).Hash` against
`SHA256SUMS`, run the same `gh attestation verify` (including `--source-ref`,
and the identity for the version),
and unzip.

To read the SBOM: `libtea-X.Y.Z.cdx.json` is plain JSON. It names the
supplier and links to the security contact and to the VEX document
[`vex/libtea.vex.cdx.json`](../vex/libtea.vex.cdx.json), which says whether
advisories against the CLI's dependencies affect a release.

## What each check proves, and what it does not

- **`SHA256SUMS`** is served from the same release as the archives. It catches
  a damaged or partial download. It is **not** an independent proof of origin:
  whoever could replace the archive could replace this file.
- **The attestation** states that GitHub Actions ran this repository's release
  workflow at a recorded commit and produced a file with that digest. It
  does not say the source is free of defects or malicious changes, that the
  maintainers reviewed it, or that the toolchain and runner were trustworthy.
  `gh attestation verify` checks it against GitHub's records. Pass
  `--signer-workflow` and `--source-ref` as shown: without them an
  attestation made by some other workflow, or by the same workflow for another
  tag, or a branch, would satisfy the check, and so would an older
  release's genuine archive renamed to the version you asked for. With
  `--source-ref "refs/tags/v$VERSION"` the attestation must be for the tag you
  are installing. Archives and the SBOM carry the full tag version in their
  names (a tag `v1.2.3-rc.1` gives `libtea-1.2.3-rc.1-...`), and
  the release workflow refuses to attest any other set of file names.
- **The SBOM** lists what `Cargo.lock` resolves for the CLI at the tagged
  commit. It is an inventory, not a vulnerability assessment; the VEX
  document records the assessments that were made. Third-party components
  carry what `cargo-cyclonedx` writes, which includes no supplier.
- **Not provided:** the binaries are not code-signed or notarized. macOS
  Gatekeeper and Windows SmartScreen may warn about them. The build is not
  claimed to be bit-for-bit reproducible (archives are deterministic given the
  binary; the compiler output is not verified to be).

## In GitHub Actions

`docs/github-action.md` describes an action that does the download, the
SHA-256 check and the attestation check for you and then runs a command.

## From crates.io (0.2.0 and later)

From 0.2.0, `libtea-cli` is published to crates.io. Versions
0.1.x are not; for them use the archives above or build from a tag (below).
It needs Rust 1.89 or newer.

```sh
cargo install libtea-cli --version X.Y.Z --locked
libtea --version
```

`--locked` builds with the `Cargo.lock` packaged with the crate, that is the
dependency versions recorded when it was packaged; without it Cargo resolves the
newest compatible versions instead. This route **has none of the checks above**:
there is no `SHA256SUMS` and no build-provenance attestation. Cargo checks each
downloaded crate against the checksum in the crates.io index, which proves only
that you got what crates.io serves, not which commit or workflow it was built
from. The crate is uploaded from a maintainer's machine, not by the release
workflow. You compile the binary yourself, so nothing ties it to the attested
archives. If you need the attestation, use the archives.

## With cargo-binstall (0.2.3 and later)

From 0.2.3, the `libtea-cli` crate tells
[cargo-binstall](https://github.com/cargo-bins/cargo-binstall) where the
release archives are, so it downloads the binary instead of compiling it:

```sh
cargo binstall libtea-cli --version X.Y.Z
libtea --version
```

binstall takes the archive for your target from the GitHub release `vX.Y.Z`
and installs the `libtea` binary from it. It does **not** check `SHA256SUMS`
or the build-provenance attestation. To verify, download the archive and run
the checks above instead. The crate turns off binstall's quick-install
strategy, which would fetch a binary built by a third party rather than by
`release.yml`. If no archive matches your target, binstall falls back to
`cargo install`, which is the crates.io route above. For 0.2.2 and earlier the
crate has no binstall metadata, and binstall finds no archive.

## With Homebrew (0.2.2 and later)

On macOS and Linux:

```sh
brew install mehrn0ush/tap/libtea
libtea --version
```

The formula in `Mehrn0ush/homebrew-tap` (the tap has not moved with the
repository) downloads the release archive from `sbomify/libtea-rs` for
your platform: darwin on macOS, and the statically linked musl build on
Linux. Homebrew checks the archive against the SHA-256 written in the
formula. Those values are copied from the release's `SHA256SUMS` after it
passes `gh attestation verify`, but Homebrew does not check the attestation
itself. To check it, verify the archive as described above. The tap is
updated by hand after each release, so it can lag behind a new release.

## Build from source instead

```sh
git clone https://github.com/sbomify/libtea-rs && cd libtea-rs
git checkout vX.Y.Z
cargo build --release --locked -p libtea-cli     # needs Rust 1.89 or newer
```
