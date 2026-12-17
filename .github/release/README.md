# Publishing Linux binaries

Add user-visible changes under Unreleased in CHANGELOG.md. At release time, move them under
a heading like `## 0.1` matching the desktop Cargo version (omit a zero patch). Merge through
a PR. On the reviewed master commit, tag and push just that version, e.g.:

```sh
git tag -a v0.1 -m 'Saambha 0.1'
git push origin v0.1
```

CI builds and checks the packages on pull requests too. Only a matching version tag publishes
the tested files, their SHA256SUMS and the matching changelog section after all checks pass.
