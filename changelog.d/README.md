# Changelog fragments

Each pull request that people upgrading would notice adds **one file here**
instead of editing CHANGELOG.md, so two branches never conflict on it.

Name it `<slug>.<type>.md`, where `<slug>` is a short lowercase-and-dashes
name for the change and `<type>` is one of:

`added`, `changed`, `deprecated`, `removed`, `fixed`, `security`,
`breaking-change`

The file holds the entry exactly as it will read in the changelog: a bullet
whose bold lead sentence says what changed for the reader, then the detail,
wrapped at about 72 columns.

    - **A machine you just added takes the newest release right away.** Once
      your other machines can see it, ...

`security` becomes `### Security`, which marks the release a security
release (signed into release.json, and what auto-upgrade acts on); use it
only for that. `breaking-change` becomes `### Breaking change`, and must
have been announced at least one release and 14 days ahead.

Test-only and CI-only changes get no fragment. `scripts/changelog.sh check`
validates the names; `scripts/changelog.sh assemble VERSION` is run when a
release is cut and turns the fragments into the version's section.
