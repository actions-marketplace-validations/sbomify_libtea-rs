#!/usr/bin/env bash
# Verify the build-provenance attestation of the downloaded archive.
#
# Env:  ARCHIVE_PATH  the verified archive                        required
#       VERSION       the release version (no leading v)        required
#       REPO          owner/name, default sbomify/libtea-rs
#       ATTESTATION   auto | required | skip   (default auto)
#       GH_TOKEN      read-only token for the GitHub API (optional)
#
#   auto      verify when `gh` is installed; fail if verification fails;
#             warn and continue only when `gh` is missing
#   required  as auto, but a missing `gh` is a failure
#   skip      do not verify
#
# What a pass means: GitHub's records say this repository's release workflow,
# running for the tag refs/tags/v$VERSION, produced a file with this digest.
# The tag ref is part of the check, so an attestation made for another tag, a
# branch or a dry run does not satisfy it, and neither does an older release's
# archive renamed to this version. It does not say the source is safe.
#
# Which repository signed: the project moved from Mehrn0ush/libtea-rs to
# sbomify/libtea-rs after 0.2.3. The 0.x releases 0.1.0 to 0.2.3 were built and
# attested before the move, so their certificates name Mehrn0ush/libtea-rs and
# GitHub lists their attestations under the Mehrn0ush account (a lookup by
# repository finds nothing). CalVer releases are built and attested in
# sbomify/libtea-rs. For either name of the project the identity follows from
# the version and nothing else; a 0.x version outside the table below, or any
# other version that is not CalVer, is refused.
#
# Names can be reused: an account or repository can be deleted and recreated
# with the same name. So for this project a pass also needs the immutable
# repository ID that the transfer kept, 1413287955, in the certificate of every
# verified attestation, and for a 0.x release the commit its tag points at.
# Both are read from the certificate gh verified (Fulcio's
# sourceRepositoryIdentifier and sourceRepositoryDigest extensions), not from
# the provenance statement, which the workflow writes.
#
# Any other REPO (a fork) is checked against itself by name only: its
# repository ID is not known here.
#
# Exit status: 0 verified or skipped by policy, 1 failure.

set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=scripts/action/common.sh
. "$here/common.sh"
unset TEA_API_KEY_ID TEA_API_KEY_SECRET

mode="${ATTESTATION:-auto}"
case "$mode" in auto | required | skip) ;; *) die "attestation must be auto, required or skip" ;; esac
[[ "$mode" != "skip" ]] || { warn "attestation verification skipped by request"; exit 0; }

archive="${ARCHIVE_PATH:-}"
[[ -f "$archive" ]] || die "ARCHIVE_PATH is not a file"
repo="${REPO:-sbomify/libtea-rs}"
valid_repo "$repo" || die "repo must look like owner/name"
version="${VERSION:-}"
valid_version "$version" || die "VERSION must be set to the release version (for example 1.2.3)"
# The archive name carries the version; it must be the version being verified.
name="$(basename "$archive")"
rest="${name#"libtea-$version-"}"
# What follows the version must be the target, so libtea-1.2.3-dryrun.1-... is
# not accepted as version 1.2.3.
if [[ "$rest" == "$name" || ! ( "$rest" == x86_64-* || "$rest" == aarch64-* ) ]]; then
  die "the archive name does not carry version $version"
fi

# The repository ID of sbomify/libtea-rs, formerly Mehrn0ush/libtea-rs. It
# stayed the same through the transfer.
project_repo_id=1413287955

# The 0.x releases, attested as Mehrn0ush/libtea-rs, and the commit each tag
# points at. No other 0.x version will be released (CalVer replaced them).
legacy_commit() {
  case "$1" in
    0.1.0) echo 42d04f8e7c3e4163aa41e07fe249eae651b06d2e ;;
    0.1.1) echo 1a3538f8e0ff8e6c7f74f2edd623b31e98ccc248 ;;
    0.1.2) echo 9c77bed5585c300f7e84984cb49fba1937cc9d55 ;;
    0.1.3) echo cef847ae48f8eab385692647e9ae4d622d784ffb ;;
    0.1.4) echo bcc9c7383b9a339ea9e5c31c689f17aadf315cde ;;
    0.1.5) echo e5b19d364f3c2a409c8ffc2fb16e696c180ef892 ;;
    0.1.6) echo 35eaf5033c3b903947c271fc7c692228f991bc34 ;;
    0.1.7) echo aa185288bc73180f4d02c5ee375148c61f9a89e4 ;;
    0.1.8) echo fce7a0150f9dd4f6eaeba28727651776e132258d ;;
    0.2.0) echo 6f7499db0ff1b540f3cf8aca444d31f96746ecd6 ;;
    0.2.1) echo 4748a323db9effcb0529c8931781b6857d75afce ;;
    0.2.2) echo 4d3873fa8aaf21364c037de1659c37abda2aa9c0 ;;
    0.2.3) echo 17a972f5f2066539ee67a514e2625d0b8ad9b5d3 ;;
    *) return 1 ;;
  esac
}

# YY.MM.MICRO, month not zero-padded, with the optional dry-run suffix that
# scripts/check-release-tag.sh accepts.
calver() {
  [[ "$1" =~ ^[0-9]{2}\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)(-[0-9A-Za-z.]+)?$ ]]
}

signer="$repo"
lookup=(--repo "$repo")
want_id=""
want_commit=""
if [[ "$repo" == "sbomify/libtea-rs" || "$repo" == "Mehrn0ush/libtea-rs" ]]; then
  want_id="$project_repo_id"
  if want_commit="$(legacy_commit "$version")"; then
    signer="Mehrn0ush/libtea-rs"
    lookup=(--owner Mehrn0ush)
  elif calver "$version"; then
    want_commit=""
    signer="sbomify/libtea-rs"
    lookup=(--repo sbomify/libtea-rs)
  else
    die "version $version is neither a 0.x release of this project (0.1.0 to 0.2.3) nor CalVer (YY.MM.MICRO); no signer is known for it"
  fi
fi

if ! command -v gh >/dev/null 2>&1; then
  [[ "$mode" != "required" ]] || die "gh is not installed and attestation=required"
  warn "gh is not installed; the attestation was not verified (the SHA-256 check still passed)"
  set_output attestation "not-checked"
  exit 0
fi

# --signer-workflow pins the repository and the workflow that signed, also
# when the lookup is by owner.
check=(attestation verify "$archive" "${lookup[@]}"
  --signer-workflow "$signer/.github/workflows/release.yml"
  --source-ref "refs/tags/v$version")

if [[ -z "$want_id" ]]; then
  gh "${check[@]}" >/dev/null ||
    die "attestation verification failed for $(basename "$archive")"
else
  # One line per verified attestation, from the certificate gh checked:
  # ["<repository ID>","<source commit>"]. tojson keeps a missing field (null),
  # a number or a newline from passing for the expected string.
  fields='.[].verificationResult.signature.certificate | [.sourceRepositoryIdentifier, .sourceRepositoryDigest] | tojson'
  results="$(gh "${check[@]}" --format json --jq "$fields")" ||
    die "attestation verification failed for $(basename "$archive")"
  [[ -n "$results" ]] ||
    die "attestation verification returned no verified attestation for $(basename "$archive")"
  while IFS= read -r line; do
    [[ "$line" =~ ^\[\"([^\"\\]*)\",\"([^\"\\]*)\"\]$ ]] ||
      die "the verified certificate lacks a repository ID or source commit for $(basename "$archive")"
    id="${BASH_REMATCH[1]}"
    commit="${BASH_REMATCH[2]}"
    [[ "$id" == "$want_id" ]] ||
      die "the attestation was signed in repository ID ${id:-(empty)}, not $want_id ($signer)"
    [[ "$commit" =~ ^[0-9a-f]{40}$ ]] ||
      die "the verified certificate carries no valid source commit for $(basename "$archive")"
    if [[ -n "$want_commit" ]]; then
      [[ "$commit" == "$want_commit" ]] ||
        die "the attestation was built from commit $commit, not $want_commit (v$version)"
    fi
  done <<<"$results"
fi
printf 'attestation verified for %s\n' "$(basename "$archive")"
set_output attestation "verified"
