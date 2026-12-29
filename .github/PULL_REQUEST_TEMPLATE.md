<!-- Thank you! CONTRIBUTING.md explains how a change gets into graineo. -->

**What and why**
<!-- Related issue, if there is one: #… -->


**How tested**
<!-- Commands, computer and system, cameras/files. What could you not test?
     Interface: screenshots. Image processing: comparison pictures and differences. Speed: times before and after. -->


**One sentence for the changelog** (if users will notice the change)


**Checklist**
- [ ] Every commit is signed off (`git commit -s`, Developer Certificate of Origin)
- [ ] It builds, and the tests of the crates I touched pass
- [ ] A bug fix or new logic comes with a test, or I say why not
- [ ] Tested with an own data folder (`GRAINEO_DATA_DIR`), not with a real library

If it applies:
- [ ] New visible texts use `crate::tr` and have an English translation (`crates/app/locales/en-ui.tsv`)
- [ ] GPU code: a processor version exists and a test compares both
- [ ] Touches `crates/x3f`, `crates/develop` or `third_party/x3fuse-core`: the maintainer should run the Sigma check
- [ ] Changes in `third_party/` are listed in its `MODIFICATIONS.md`; new third-party code or data is listed in `THIRD_PARTY.md`
