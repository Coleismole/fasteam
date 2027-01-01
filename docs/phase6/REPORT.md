# Phase 6 report: installer, updates, first start, release

Date: 2027-01-01. Contract: [SPEC.md](SPEC.md). The product got its name, Hushwisp, in this phase.

## Result

Built: one setup program per user without admin rights, uninstall, a first page with the risks before anything of Steam is loaded, a
Settings tab, start with Windows, signed updates after a click, a workflow that makes the draft of a release, and templates for winget.

**Version 0.1.0 was published on 2027-01-01 by the owner, as a pre-release.** It holds Phases 1 to 4 and this one. Before that he
installed it on his own PC: setup, first page, QR sign-in, library, friends, web window, closing and quitting worked.

**Updates are built, but switched off:** there is no signing key, and no whole update between two releases has been tried (W-3). Only the
owner may make the keys. Until then no version looks for another one.

## Verified

- **The job `install` on GitHub's throwaway machine**, with the files of the release: install as administrator and as normal user, update
  with and without a running program, a new version that does not start and is put back, a refused older version, uninstall. Nothing of
  ours was left.
- **The files of 0.1.0:** SHA-256 and GitHub's proof of origin fit the tag. Windows Defender found nothing. The signature of that proof was
  not checked with GitHub's own tool.
- Setup 15.4 MB, zip 7.1 MB, with a limit of 25 MB each.
- The scenario `upd-after` keeps the limits of the tray.

## Not verified

- I-1 to I-6 but for the plain install, and W-1 to W-4: Smart App Control, real admin rights from a split token, two Windows sessions, a
  second drive, a real power cut, a real update with a real key.
- winget, because nothing was sent in.
- The result of a failed update can name the wrong reason after a power cut.

## Reviews

Four reviews: one for everything that verifies, one for everything that replaces and deletes, one for the host, and one for window and
packaging. The most important findings, all fixed:

- The script that signs a release could be led to sign a text that was swapped after the check.
- Uninstalling could leave sign-in cookies behind and still report success.
- Uninstalling could never finish if the folder of the programs was moved to another drive.
- A web page of Steam could be opened before the risk had been accepted.
- A held Enter could tick "I have understood this".

The first four runs of the release build failed. Every cause was in the tests or their data: races on a slow machine, a folder
with other rights on GitHub's drive, and a signed file that still had the old name. CI now runs a failed test program once more, alone,
and says so.
