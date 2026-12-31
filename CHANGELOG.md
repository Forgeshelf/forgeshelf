# Changelog

## [0.11.1](https://github.com/Forgeshelf/forgeshelf/compare/v0.11.0...v0.11.1) (2026-12-31)


### Bug Fixes

* **deps:** Update Rust crates ([982b8c2](https://github.com/Forgeshelf/forgeshelf/commit/982b8c23ea5f476d97147034dfac482f1a15b259))
* **deps:** Update Rust crates ([f190ad2](https://github.com/Forgeshelf/forgeshelf/commit/f190ad24629b85ebc8ce51d2aac1e678db7eb861))

## [0.11.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.10.0...v0.11.0) (2026-12-31)


### Features

* **persistence:** name sources differing only in case before the index ([99a75ff](https://github.com/Forgeshelf/forgeshelf/commit/99a75ff9813ef876cdbc3f2eb052f233a6a04cb9)), refs [#127](https://github.com/Forgeshelf/forgeshelf/issues/127)
* **persistence:** refuse sources differing only in case in the database ([e4779d1](https://github.com/Forgeshelf/forgeshelf/commit/e4779d109304cd9b1c2f883dfe30add9eddce575)), refs [#127](https://github.com/Forgeshelf/forgeshelf/issues/127)


### Bug Fixes

* **core:** compare cache origins whatever the case of owner and repo ([6d0b21f](https://github.com/Forgeshelf/forgeshelf/commit/6d0b21f895a78c93a954146e6626755eb0f341a5)), refs [#128](https://github.com/Forgeshelf/forgeshelf/issues/128)
* **deps:** Update Rust crates ([e1ffa8c](https://github.com/Forgeshelf/forgeshelf/commit/e1ffa8c4cee6104e4adba83bb27ecbd449ebe9b8))
* **deps:** Update Rust crates ([b5ae1cc](https://github.com/Forgeshelf/forgeshelf/commit/b5ae1cc6e07402d12258597b14f99e8ecc845aea))
* **deps:** update ws and glob past their advisories ([422eb17](https://github.com/Forgeshelf/forgeshelf/commit/422eb179f676484cc4db88c302d2bd356cc755d9))
* **deps:** update ws and glob past their advisories ([aed1190](https://github.com/Forgeshelf/forgeshelf/commit/aed1190da51a22acb9700d138b901a5a03b48222)), refs [#133](https://github.com/Forgeshelf/forgeshelf/issues/133)
* match cache proofs whatever the case of owner and repo ([18d13b3](https://github.com/Forgeshelf/forgeshelf/commit/18d13b366e8a0dd4631b91ce6f209eba5fa54a71))
* **persistence:** match cache proofs whatever the case of owner and repo ([24e2198](https://github.com/Forgeshelf/forgeshelf/commit/24e2198c8e06d235bb82b048842f9bd12c011bab)), refs [#128](https://github.com/Forgeshelf/forgeshelf/issues/128)
* **persistence:** refuse sources differing only in case in the database ([3e2f6e0](https://github.com/Forgeshelf/forgeshelf/commit/3e2f6e06d4c80d6de2408cab5979d22f4a3039bc))

## [0.10.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.9.0...v0.10.0) (2026-12-30)


### Features

* add a keyring sealing secrets at rest ([20107df](https://github.com/Forgeshelf/forgeshelf/commit/20107df233eaf8d1ab5050a3d11fdbc3968d7639)), refs [#114](https://github.com/Forgeshelf/forgeshelf/issues/114)
* encrypt notification channel settings at rest ([1973e5b](https://github.com/Forgeshelf/forgeshelf/commit/1973e5b34fb6876056653cf4332db1299fcfba94))
* encrypt notification channel settings at rest ([cc773f6](https://github.com/Forgeshelf/forgeshelf/commit/cc773f6c99c545a45fb9248be6000ab5dfc7a679)), refs [#114](https://github.com/Forgeshelf/forgeshelf/issues/114)
* **storage:** add a circuit breaker around the S3 store ([e30e50f](https://github.com/Forgeshelf/forgeshelf/commit/e30e50f2ef2a9242ee1ee9d3109c1004ce2d2ca2)), refs [#113](https://github.com/Forgeshelf/forgeshelf/issues/113)


### Bug Fixes

* **core:** blame packageName when it is the refused command ([aa7769f](https://github.com/Forgeshelf/forgeshelf/commit/aa7769f64a02e66004d2b81d3f7e34e1fecdc9ed)), refs [#112](https://github.com/Forgeshelf/forgeshelf/issues/112)
* **core:** follow-ups to the distribution name refusal ([1a1d8ec](https://github.com/Forgeshelf/forgeshelf/commit/1a1d8ec9230de57468d20ec95577627621e3ec55))
* **core:** list every root in the distribution directory refusal ([0f95657](https://github.com/Forgeshelf/forgeshelf/commit/0f95657f1f7da5e3f59106602af24de20b5bd110)), refs [#112](https://github.com/Forgeshelf/forgeshelf/issues/112)
* **forge:** apply one proxy-address rule at startup and runtime ([db5b051](https://github.com/Forgeshelf/forgeshelf/commit/db5b051cc4d2fe1f3cf86f3751d83a898768b749))
* **forge:** apply one proxy-address rule at startup and runtime ([70eaee8](https://github.com/Forgeshelf/forgeshelf/commit/70eaee8c5199ac86f0baca5f2596887b539d502a)), refs [#117](https://github.com/Forgeshelf/forgeshelf/issues/117)
* **janitor:** report an unreadable index as a task warning ([cce3b5e](https://github.com/Forgeshelf/forgeshelf/commit/cce3b5ee92e99c9df66223d6ee86655a3e9065e3)), refs [#113](https://github.com/Forgeshelf/forgeshelf/issues/113)
* **sources:** accept a privacy switch already made meanwhile ([1b702ed](https://github.com/Forgeshelf/forgeshelf/commit/1b702ed69a856ae5cdaa8a15284ba68a1d666f51)), refs [#115](https://github.com/Forgeshelf/forgeshelf/issues/115)
* **sources:** compare owner and repo whatever their case ([eaaff3f](https://github.com/Forgeshelf/forgeshelf/commit/eaaff3f15251142004d62b2be256c22bdb05a165)), refs [#115](https://github.com/Forgeshelf/forgeshelf/issues/115)
* **sources:** fix races and case handling around source updates and moves ([2862438](https://github.com/Forgeshelf/forgeshelf/commit/28624385e55b95d5d6834acd8fb20ba27a799ddb))
* **sources:** keep a privacy choice from the startup visibility check ([8f98837](https://github.com/Forgeshelf/forgeshelf/commit/8f98837dae9c1b299dbc83b8766182e8e5b5e77e)), refs [#115](https://github.com/Forgeshelf/forgeshelf/issues/115)
* **sources:** lock the source row while deleting it ([ae73c0e](https://github.com/Forgeshelf/forgeshelf/commit/ae73c0e0a51b62d8592e0f887b5aa1d7a2ab6b6d)), refs [#115](https://github.com/Forgeshelf/forgeshelf/issues/115)
* **sources:** refuse a source update based on a stale read ([e7bdc6d](https://github.com/Forgeshelf/forgeshelf/commit/e7bdc6d3a2d9bdd78680cc5243a04ebe3ead888c)), refs [#115](https://github.com/Forgeshelf/forgeshelf/issues/115)
* **sources:** retire the former repository's releases when a source moves ([748ae91](https://github.com/Forgeshelf/forgeshelf/commit/748ae91cc23897b52c1c7eb94a1e59c0cac75d71)), refs [#115](https://github.com/Forgeshelf/forgeshelf/issues/115)
* **storage:** bound object store calls with a timeout ([5637c4a](https://github.com/Forgeshelf/forgeshelf/commit/5637c4afdb7760c362f04a4ee82da830c0cb8f6a)), refs [#113](https://github.com/Forgeshelf/forgeshelf/issues/113)
* **storage:** bound store calls and add an S3 circuit breaker ([a61996c](https://github.com/Forgeshelf/forgeshelf/commit/a61996cc06fe2a08bf02cfe8b1d92734eddf0e7a))
* **sync:** drop poll results of a repository the source no longer watches ([84d02f2](https://github.com/Forgeshelf/forgeshelf/commit/84d02f2ffcf9db2625e6a104f25a8875fe3355a1)), refs [#115](https://github.com/Forgeshelf/forgeshelf/issues/115)
* **web:** gate repositories and API tokens on permissions ([c13048d](https://github.com/Forgeshelf/forgeshelf/commit/c13048de8487eb2fc57b18692624ef8ccd624e1c)), refs [#116](https://github.com/Forgeshelf/forgeshelf/issues/116)
* **web:** gate views on permissions and keep the task stream open ([eb451f1](https://github.com/Forgeshelf/forgeshelf/commit/eb451f1c075722ec7530cf59da39f44bfce34f6b))
* **web:** keep reopening the task stream while the tasks may be read ([90d54ad](https://github.com/Forgeshelf/forgeshelf/commit/90d54add1963945814ef72a6739c47077d882d3e)), refs [#116](https://github.com/Forgeshelf/forgeshelf/issues/116)

## [0.9.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.8.2...v0.9.0) (2026-12-29)


### ⚠ BREAKING CHANGES

* **recipes:** recipes may no longer name their package or system user like a package Debian, Ubuntu, Fedora, Alpine or Arch Linux ship or that common third-party repositories ship among Debian's most installed (popcon: docker-ce, google-chrome-stable…), or like a directory those packages own below /etc, /usr/lib, /usr/share, /var/lib, /var/log, /var/cache or /run, nor take the newly reserved names (node, lua, php, fish, zsh, sh, fonts, locale, gems, gio, modules, python3.x, pacman, apk, private, user, log, initramfs, multiarch triplets…); binaryName may no longer be a reserved name, a command the package scripts run or that grants privileges, or one of Alpine's busybox applets and base commands (date, ip, awk, vi, wget…). The distributionPackage recipe warning is gone from the API. A stored recipe breaking these rules is no longer built and its packages leave the indexes until it is fixed; the old packages do not come back. Clients that installed the old package must remove it (or reinstall the distribution's) before installing the renamed one, since dpkg, rpm, pacman and apk refuse to overwrite files another package owns.
* **tokens:** instance maintainers only see and revoke the read tokens they created.
* **users:** holders of an admin grant on the instance can no longer give the admin role, manage administrator accounts, or add or remove administrator group rules.
* **group-rules:** deleting a group rule takes its grant or the admin role back at once from every account of its provider, including accounts another rule also covers, until their next sign-in.
* **auth:** signing out ends every session of the account, on all devices, and a new password set by an administrator signs the account out everywhere.
* **janitor:** events older than a year are deleted, so the activity feed and GET /api/v1/events no longer list them.

### Features

* **apt:** optional Valid-Until on Release, signed again halfway ([860783c](https://github.com/Forgeshelf/forgeshelf/commit/860783cba186f0c4010d6375ebce109e2f77ee03)), refs [#75](https://github.com/Forgeshelf/forgeshelf/issues/75)
* **auth:** revoke sessions on logout, password change and disable ([a845276](https://github.com/Forgeshelf/forgeshelf/commit/a84527601140352ded5e23de2ace48202e6380ee))
* **catalog:** check yq's keyless signature bound to the release tag ([a714297](https://github.com/Forgeshelf/forgeshelf/commit/a714297f04cfc7f8f95753115a14f76e472ba377)), refs [#75](https://github.com/Forgeshelf/forgeshelf/issues/75)
* **group-rules:** require the full DN in new LDAP rules ([2e512c8](https://github.com/Forgeshelf/forgeshelf/commit/2e512c808e4e51d5e758bcb50b90c75b7abd42d1)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **publisher:** warn about the same package from several sources ([6ea332b](https://github.com/Forgeshelf/forgeshelf/commit/6ea332b71f78490287810014e145f07172513c0b)), refs [#75](https://github.com/Forgeshelf/forgeshelf/issues/75)
* **recipes:** require the release tag in the minisign trusted comment ([05176f6](https://github.com/Forgeshelf/forgeshelf/commit/05176f6e5c39901a8a23f4e02f4d8fdea4bd9b22)), refs [#75](https://github.com/Forgeshelf/forgeshelf/issues/75)
* **recipes:** warn when upstream checks are not bound to the release tag ([7b60049](https://github.com/Forgeshelf/forgeshelf/commit/7b6004909c307b5ba541dd5e1536aba218ac95ce)), refs [#75](https://github.com/Forgeshelf/forgeshelf/issues/75)
* revoke sessions and harden administrator and group-rule checks ([6d9ae18](https://github.com/Forgeshelf/forgeshelf/commit/6d9ae1831a2f0065c7e96ea4e109470baedc01ab))


### Bug Fixes

* **cache:** count a cache hit only on the blob the request reads ([752177d](https://github.com/Forgeshelf/forgeshelf/commit/752177df83a4a90d36990cc5f51706d31155452a))
* **cache:** leave a cached file a request is reading to the next eviction ([640e05b](https://github.com/Forgeshelf/forgeshelf/commit/640e05bc3afe0aad59577e3b37558466bfb29d3a))
* **cors:** reflect only local origins in dev mode ([d6556cd](https://github.com/Forgeshelf/forgeshelf/commit/d6556cd3dec4276e067e0a3ceb6ff15d5a10151a)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **deps:** Update Rust crates ([730a95e](https://github.com/Forgeshelf/forgeshelf/commit/730a95e5c9fb358a909a80589f06e72e695e4a21))
* **deps:** Update Rust crates ([8fa2b2d](https://github.com/Forgeshelf/forgeshelf/commit/8fa2b2d21156331a8588afbb73ed1e31af4cdc76))
* **forge:** bound Forgejo and GitLab release listing and lookup memos ([8e67048](https://github.com/Forgeshelf/forgeshelf/commit/8e67048f2e5ff7d92c22d3d19d735dd1245d8f8d))
* **forge:** fail a Forgejo or GitLab listing cut at the page cap ([1ea824d](https://github.com/Forgeshelf/forgeshelf/commit/1ea824dd879ccf015a25b17e0a490e5efadddf37))
* **group-rules:** compare a short name written as an RDN escaped ([bcd5cf3](https://github.com/Forgeshelf/forgeshelf/commit/bcd5cf377aa8f6f6b195f7aa2441ae241a16aed4)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** compare LDAP group DNs as the directory does ([b706ed1](https://github.com/Forgeshelf/forgeshelf/commit/b706ed15cb23fb629349a520e275287251623013)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** ignore only ASCII spaces in is_dn and attribute types ([1d22cf0](https://github.com/Forgeshelf/forgeshelf/commit/1d22cf07bdb48227eae8837c268b561937dc8924)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** keep escaped spaces when normalizing LDAP DNs ([a249316](https://github.com/Forgeshelf/forgeshelf/commit/a249316b420bad2c54ff43616eb3ad87571df0ac)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** match short names against single-RDN groups again ([61e73df](https://github.com/Forgeshelf/forgeshelf/commit/61e73df3f45bc2176bac1e6ebb793f5cac677838)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** never let a first RDN value stand for a DN ([373a6f6](https://github.com/Forgeshelf/forgeshelf/commit/373a6f68ffd07ec2af52b82cca91dbfbd781cd02)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** refuse a rule that duplicates another ([2b7b0a8](https://github.com/Forgeshelf/forgeshelf/commit/2b7b0a8edf3ff75548d88290231c1b5fa538a71d)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** take back what a deleted rule gave ([4a66e2a](https://github.com/Forgeshelf/forgeshelf/commit/4a66e2acfb87fa351c3b061f699fc55a7bdb9349))
* **group-rules:** tell DNs from short names more strictly ([44a73bb](https://github.com/Forgeshelf/forgeshelf/commit/44a73bbacfe50de8f0259d536a21aa18d2f7f42c)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** trim a first RDN value only of unescaped spaces ([b9af21d](https://github.com/Forgeshelf/forgeshelf/commit/b9af21dc834fdda3b46579ddcd07f9492faa10e4)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** trim OIDC and GitHub rule groups as before ([33c3745](https://github.com/Forgeshelf/forgeshelf/commit/33c37450cc383424556e4a250774bb032288e9ad)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **group-rules:** trim only ASCII spaces around LDAP names ([ff8941f](https://github.com/Forgeshelf/forgeshelf/commit/ff8941fdb1a6eb851b629ba36496af96c820bb47)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **http:** serve pool files only when the shelf selects or lists them ([b4bb55a](https://github.com/Forgeshelf/forgeshelf/commit/b4bb55a6cd37470690810743e55694cab18bcdfe)), refs [#75](https://github.com/Forgeshelf/forgeshelf/issues/75)
* **janitor:** prune old events and the package headers nothing needs ([730edfc](https://github.com/Forgeshelf/forgeshelf/commit/730edfc46208efe295bfdc4d0af3f321c3c5b1ce))
* **ldap:** disable gone accounts before applying the rules ([5f781c4](https://github.com/Forgeshelf/forgeshelf/commit/5f781c40e5ce35880933bfee866722ee7937aa66)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **ldap:** log a failure to read the group rules at startup ([481b9cd](https://github.com/Forgeshelf/forgeshelf/commit/481b9cd899f083177ebaa2a7811546d1a9f39d0d)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **ldap:** never let the daily check disable the last administrator ([cad78ca](https://github.com/Forgeshelf/forgeshelf/commit/cad78ca4d2b7a209e45290f5d96a66b76a38c2ee)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **notify:** forget a channel's turns once no attempt waits for them ([6b4f5e4](https://github.com/Forgeshelf/forgeshelf/commit/6b4f5e4cc74da3f4b5260ec1e0ade130c9ffb197))
* **notify:** give a pending slot back as each delivery finishes ([bd434eb](https://github.com/Forgeshelf/forgeshelf/commit/bd434eb23bbb446a1d0ec09a32c89f1126749c33))
* **notify:** hold no delivery turn between the attempts of a retry ([995278e](https://github.com/Forgeshelf/forgeshelf/commit/995278ee9b9545ff5bfa049d71934d86d714eb28))
* **notify:** hold the proxied lookup turn for the lookup only ([74350a6](https://github.com/Forgeshelf/forgeshelf/commit/74350a6f15296c63befbcf1b729525facd106c66))
* **notify:** keep a proxied lookup turn until the lookup really ends ([9a93d10](https://github.com/Forgeshelf/forgeshelf/commit/9a93d10c1dd350b0ad88f903328456aa846cc21c))
* **notify:** keep the latest delivery outcome of a channel ([1ee324b](https://github.com/Forgeshelf/forgeshelf/commit/1ee324b0ca818896817a86a2b260b22e9508a082))
* **notify:** let go of a channel's turns under the map lock ([dd9a5df](https://github.com/Forgeshelf/forgeshelf/commit/dd9a5df1985073318084865ccb074f900abef487))
* **notify:** retry only the SMTP errors that may pass ([d6f75c3](https://github.com/Forgeshelf/forgeshelf/commit/d6f75c358a7c3f224ccb5d957578f5a0868bf377))
* **notify:** take turns for the proxied lookup slots, and retry when busy ([63ec57a](https://github.com/Forgeshelf/forgeshelf/commit/63ec57aad6a51e408237f6ae893fe63ad22f5f35))
* **recipes:** refuse distribution package names, reserve system directories ([19fdaca](https://github.com/Forgeshelf/forgeshelf/commit/19fdaca7b76b90551a7fa91d6d83f53aeb2b3294))
* robust notifications, builds, forge listings and janitor ([98e269d](https://github.com/Forgeshelf/forgeshelf/commit/98e269d75b0fdff9dc6f47b2fbde00f4c211400e))
* **signing:** protect the stored copy of a key file set before the passphrase ([c0ce428](https://github.com/Forgeshelf/forgeshelf/commit/c0ce428943dc45930d961402b6361bc105f507bc))
* **sources:** answer 204 when a deleted source's files cannot be checked ([1defba2](https://github.com/Forgeshelf/forgeshelf/commit/1defba2cf062c746f34ca3ba083991c48bad0817))
* **sources:** delete a deleted source's built files under the builder's lock ([8fa5eb9](https://github.com/Forgeshelf/forgeshelf/commit/8fa5eb9c68d7411aaec3d138d4aea140632559df))
* **sources:** list a deleted source's built files under the builder's lock ([ffcc772](https://github.com/Forgeshelf/forgeshelf/commit/ffcc7727947de11ceb880ff4977216167d5ac996))
* **sync:** build packages outside the indexing and publication loop ([b5e58c7](https://github.com/Forgeshelf/forgeshelf/commit/b5e58c7562f20efe15c77280ca2e87edf14891db))
* **sync:** never delete a built file a build is storing ([8d91ff3](https://github.com/Forgeshelf/forgeshelf/commit/8d91ff32802dc6f210ab3e19a6952d8451dd7ece))
* tag-bound upstream checks, refused system names and apt Valid-Until ([b0db4eb](https://github.com/Forgeshelf/forgeshelf/commit/b0db4ebec091735cdef784c4032f9f0352cda380))
* **tokens:** scope maintainers to their own read tokens ([f57a266](https://github.com/Forgeshelf/forgeshelf/commit/f57a2665930d28e726ab3fab9024a2011ec3d481))
* **users:** bump the session epoch atomically on identity links ([31abdb0](https://github.com/Forgeshelf/forgeshelf/commit/31abdb08f370853b05b1b4b1415e9e6fe816446a)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **users:** check the last active administrator in the write transaction ([fbc8542](https://github.com/Forgeshelf/forgeshelf/commit/fbc8542b6c10d34e28c3420975fe4eabc68b0399)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **users:** clear the local password when linking an identity ([f752faa](https://github.com/Forgeshelf/forgeshelf/commit/f752faae8b87e4cc18abbee03bc663575c2c4af1)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **users:** keep identity links to administrators and end sessions on link ([ca84e7e](https://github.com/Forgeshelf/forgeshelf/commit/ca84e7eee555ecd1d3a4c570bb152a5384301aa4)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **users:** keep passwords of provider accounts to administrators ([735b57a](https://github.com/Forgeshelf/forgeshelf/commit/735b57a19db39934fea722eb97caccd72cdb0fe3)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **users:** keep role pinning to administrators ([2294007](https://github.com/Forgeshelf/forgeshelf/commit/229400789c56a9ca27accdeca48cf896df814c91)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **users:** keep the admin role to accounts that have it ([e989be0](https://github.com/Forgeshelf/forgeshelf/commit/e989be05ec6325e45caf9936a593f058ce73e603))
* **users:** open a new session when linking one's own identity ([29d6152](https://github.com/Forgeshelf/forgeshelf/commit/29d61522be4dc5a227042de9a393c54dcb9da6ce)), refs [#73](https://github.com/Forgeshelf/forgeshelf/issues/73)
* **worker:** start build rounds 10 seconds apart at least ([9b6d243](https://github.com/Forgeshelf/forgeshelf/commit/9b6d2437bef9a4db1a1bfe8d35b0ca81edc9deb1))

## [0.8.2](https://github.com/Forgeshelf/forgeshelf/compare/v0.8.1...v0.8.2) (2026-12-28)


### Bug Fixes

* **deps:** Update Rust crates ([7227878](https://github.com/Forgeshelf/forgeshelf/commit/72278785b09894f3fc9dc87631c70e63b3c37f18))
* **deps:** Update Rust crates ([11233ac](https://github.com/Forgeshelf/forgeshelf/commit/11233ac4582cf83312e08ddf24158654e0e525fb))

## [0.8.1](https://github.com/Forgeshelf/forgeshelf/compare/v0.8.0...v0.8.1) (2026-12-27)


### Bug Fixes

* **deps:** Update Rust crates ([2ab112c](https://github.com/Forgeshelf/forgeshelf/commit/2ab112cecae84eecec2ff9e7f1d442da88aa8f22))
* **deps:** Update Rust crates ([0abe54a](https://github.com/Forgeshelf/forgeshelf/commit/0abe54a12bbc12ed2de78bffd113aa5847aa6d1e))

## [0.8.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.7.0...v0.8.0) (2026-12-27)


### ⚠ BREAKING CHANGES

* **recipes:** a version stays tied to the package first built for it, also once its release is deleted upstream, recreated under the same tag, or past the kept releases: its package is published with the newest kept release giving that version, and other tags are not built (`versionPublished`, `versionKept`). Upgrading from 0.7.0 switches once to the first package built for versions built in different rounds.
* **recipes:** re-tagging a release under the same version no longer replaces its published packages: the release whose package of that version is built keeps it, and a newer tag repeating it is skipped (`versionPublished`).
* **web:** once a browser has loaded the interface over HTTPS, it refuses plain HTTP for that host name for a year. Browsers ignore the header over plain HTTP.
* **api:** these list endpoints no longer answer 403 to a user without read on the instance: they answer 200 with what the caller's grants reach (an empty list without any grant). The icon endpoint answers 404 instead of 403 for a package the caller cannot read.

### Features

* **web:** let the TLS proxy send Strict-Transport-Security ([68628b2](https://github.com/Forgeshelf/forgeshelf/commit/68628b2d188c9ac31dcb5689cd7b9dabc9af7116)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **web:** send Strict-Transport-Security and Permissions-Policy ([b2ca7ad](https://github.com/Forgeshelf/forgeshelf/commit/b2ca7ad21a72d397c1e940805006de2c9ed7284d))


### Bug Fixes

* **api:** filter lists by object grants instead of requiring instance read ([1c98858](https://github.com/Forgeshelf/forgeshelf/commit/1c98858a8f39792b3a668270cae71cdf4a9fa651))
* **deps:** Update @fontsource-variable/inter (5.3.2 → 6.0.0) ([0075670](https://github.com/Forgeshelf/forgeshelf/commit/0075670245a8fca5268fb3fa76cff14c1374bed7))
* **deps:** Update @fontsource-variable/inter (5.3.2 → 6.0.0) ([a99ae99](https://github.com/Forgeshelf/forgeshelf/commit/a99ae99f81b8d290fc2b19eb002c8526f61e44ce))
* **deps:** Update Rust crates ([51d06c3](https://github.com/Forgeshelf/forgeshelf/commit/51d06c3b4c9137a73cabab96880a87e228f5c704))
* **http:** only take hashed index-v2 paths on F-Droid shelves ([d0807df](https://github.com/Forgeshelf/forgeshelf/commit/d0807df2648ae2b99d248b8e7c1d3b7a3d1bcb55)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **http:** serve F-Droid indexes by hash and revalidate detached signatures ([e524a33](https://github.com/Forgeshelf/forgeshelf/commit/e524a33db073572082e25bdac9898aa22ec0eba6)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* keep package files and published versions across release changes ([c23fdc7](https://github.com/Forgeshelf/forgeshelf/commit/c23fdc7f368e11845bf8e3aa9df53d6f7d0d9667))
* per-object grants, task stream and cache headers in the web interface ([78fabc1](https://github.com/Forgeshelf/forgeshelf/commit/78fabc1ecf6790dccae23b375438ff3aef86af5f))
* **persistence:** detach events from a source pointed at another repository ([9958cc0](https://github.com/Forgeshelf/forgeshelf/commit/9958cc0f5ab930f8aacb2f44b4bf87d4b4b6d13f)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **persistence:** keep the assets of releases gone from the forge while listed ([9554a1f](https://github.com/Forgeshelf/forgeshelf/commit/9554a1fc4962856e72aaa941c2a36d3a671d4dd0)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **persistence:** prune removed releases' assets after a grace period, under the blob lock ([b048125](https://github.com/Forgeshelf/forgeshelf/commit/b04812570486da6c8338dff341ba4cf925e1b8bf)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **persistence:** put forge-computed digests before live releases again ([c864770](https://github.com/Forgeshelf/forgeshelf/commit/c8647705c41e9a1e777bf2065cf925a1195f6ffb)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **persistence:** serialize snapshot pruning with publications on PostgreSQL ([230db4a](https://github.com/Forgeshelf/forgeshelf/commit/230db4a88b660dc8c464d4a7e321b012d95e684c)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **persistence:** serve a file from a live release before a removed one ([8e2867e](https://github.com/Forgeshelf/forgeshelf/commit/8e2867e4c13ab1d95e3c040f6f7c30202aa5b323)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **recipes:** keep a published version's package when a newer tag repeats it ([98ac77e](https://github.com/Forgeshelf/forgeshelf/commit/98ac77ed61f6c7f95f0aa2ee920fc94c9ea92d18)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **recipes:** keep a version published when the release holding it leaves ([d575db4](https://github.com/Forgeshelf/forgeshelf/commit/d575db4029c0c544f05d4dbeb7b507e0e5dd944a)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **recipes:** keep every number of an Alpine version suffix ([5bc9418](https://github.com/Forgeshelf/forgeshelf/commit/5bc94189e7e120614204b4c12964f716162de946)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **recipes:** tie each version to the release that built it first ([a822394](https://github.com/Forgeshelf/forgeshelf/commit/a822394156ca6dff663501ceac446d932c17b0de)), refs [#70](https://github.com/Forgeshelf/forgeshelf/issues/70)
* **web:** accept the same values to turn HSTS off in Caddy ([a7abe0e](https://github.com/Forgeshelf/forgeshelf/commit/a7abe0eea45bd02981ec190eafb88f7f133ebf9d)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **web:** keep built files immutable when the server revalidates them ([ccc586c](https://github.com/Forgeshelf/forgeshelf/commit/ccc586cd7959c6c0739c2fac9d0fba3fa3da30ee)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **web:** link only to http(s) download and forge addresses ([9c2f359](https://github.com/Forgeshelf/forgeshelf/commit/9c2f359c1028632915412b28067acb9f7993cda8)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **web:** open no task stream after leaving the Tasks page ([71183f4](https://github.com/Forgeshelf/forgeshelf/commit/71183f4e970207e858dae0d04a87349dd1f7d603)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **web:** pick up a new front end after an upgrade ([cf9913f](https://github.com/Forgeshelf/forgeshelf/commit/cf9913f7a7e54408a35e18a375986e031eee0267)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **web:** reload missed task updates after the stream reconnects ([ddd887a](https://github.com/Forgeshelf/forgeshelf/commit/ddd887accbdf1f6f24546f44d11728f00c772105)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **web:** rely on the tasks answer alone before opening the stream ([4ccaae4](https://github.com/Forgeshelf/forgeshelf/commit/4ccaae4a2924189c877e9c62bcb9ef25906c6aa2)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **web:** show the Users page to instance administrators by grant ([38187d7](https://github.com/Forgeshelf/forgeshelf/commit/38187d7ef6e7ea2de8b0a03ac5bc8eb01c0e81f2)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)
* **web:** stop asking for the task stream when it is refused ([d99a419](https://github.com/Forgeshelf/forgeshelf/commit/d99a419f8ba3bbb0ad5b97815aa21766a8bb366d)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)


### Performance

* **persistence:** index events by source and date ([df3ad8d](https://github.com/Forgeshelf/forgeshelf/commit/df3ad8dc888c988828d08a34e92798587c8b9c12)), refs [#72](https://github.com/Forgeshelf/forgeshelf/issues/72)

## [0.7.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.6.0...v0.7.0) (2026-12-25)


### ⚠ BREAKING CHANGES

* **http:** FORGESHELF_NOTIFY_PROXY must now include its scheme (http://, https://, socks5:// or socks5h://): a bare host:port such as
* **http:** HTTP_PROXY, HTTPS_PROXY and ALL_PROXY are no longer honoured for forge traffic; set FORGESHELF_FORGE_PROXY to a socks5:// proxy if forges are only reachable through one.
* **cache:** after the upgrade, every cached package file is downloaded again from its forge on its first request, once per origin (forge and repository) serving it.

### Features

* **forge:** send guarded clients through an optional SOCKS5 proxy ([7454e4a](https://github.com/Forgeshelf/forgeshelf/commit/7454e4ab2e71513f38b85fb6e541caa9962c17de))
* **http:** add FORGESHELF_FORGE_PROXY for forge traffic ([459c58d](https://github.com/Forgeshelf/forgeshelf/commit/459c58ded558d29cfc95da8cd8f215724b5752ed))


### Bug Fixes

* **cache:** date a cached file from the requesting origin's verification ([bb76be1](https://github.com/Forgeshelf/forgeshelf/commit/bb76be1f13e5bc35dc8f42303cb9f3bf41ee71a3))
* **cache:** evict files no watched source verified ([252731e](https://github.com/Forgeshelf/forgeshelf/commit/252731e100c748868d0227a05954799e2abc877e))
* **cache:** forget proofs in the same transaction as the change voiding them ([7d58d67](https://github.com/Forgeshelf/forgeshelf/commit/7d58d673ba6eda7b9e96b77e4866a3cf7ca72adb))
* **cache:** forget proofs when a forge or source changes upstream ([64078ee](https://github.com/Forgeshelf/forgeshelf/commit/64078ee564f2389f13bef4b206e82dcc382dcc4f))
* **cache:** lock the entry while evicting an unproven file ([935f6b6](https://github.com/Forgeshelf/forgeshelf/commit/935f6b66608602d43e44df78c9a43818795d903c))
* **cache:** record the proof of a verified copy that could not be stored ([b757cc3](https://github.com/Forgeshelf/forgeshelf/commit/b757cc39a438b6983a20d1e2e68ec02b1a4da686))
* **cache:** run the proof transactions at read committed explicitly ([67a9f1f](https://github.com/Forgeshelf/forgeshelf/commit/67a9f1f6a448071ddd9ce3fbd29f4a55d71bbcd8))
* **cache:** serve a cached file only through the origins that verified it ([2d2df9f](https://github.com/Forgeshelf/forgeshelf/commit/2d2df9fc5855d4e223947d155756a9b23556a0ed))
* **cache:** serve a cached file only through the origins that verified it ([e78f1a6](https://github.com/Forgeshelf/forgeshelf/commit/e78f1a689bafd6d7d100d1a1ed51704aeb9fb184))
* **deps:** Update Rust crate rustix (1.1.6 → 1.1.7) ([3aacb94](https://github.com/Forgeshelf/forgeshelf/commit/3aacb944be0816e060e03de602c0d8281d8280c8))
* **deps:** Update Rust crate rustix (1.1.6 → 1.1.7) ([f03cc59](https://github.com/Forgeshelf/forgeshelf/commit/f03cc596d84c010f2bbea91d9c2b07913fe8dabc))
* **forge:** compare allowed hosts with a proxy given by address ([b1c900c](https://github.com/Forgeshelf/forgeshelf/commit/b1c900c03d983503b2be93140080758d6899cb30))
* **forge:** compare destinations with the proxy's addresses ([66858f6](https://github.com/Forgeshelf/forgeshelf/commit/66858f6d41e6b8e9eae1e5aba3d8ba9fbcbc0026))
* **forge:** fail a connection when the proxy's name does not resolve ([78f45f9](https://github.com/Forgeshelf/forgeshelf/commit/78f45f919cf7b4f4446731507381653e72dfb299))
* **forge:** hand a SOCKS proxy IPv4 addresses first ([417a431](https://github.com/Forgeshelf/forgeshelf/commit/417a431e2834ed933b7165f3d8e8ab441cc83ba1))
* **forge:** ignore the proxy environment in forge clients ([48db936](https://github.com/Forgeshelf/forgeshelf/commit/48db9369a47c078f18175b11d3d8ffa32d4566a1))
* **forge:** keep forge traffic off the proxy environment, with an optional SOCKS5 proxy ([4934dfd](https://github.com/Forgeshelf/forgeshelf/commit/4934dfda5ba257a6dbd98d45a0f1f9ae7c3570c7))
* **forge:** never let an exemption allow the proxy as a destination ([eede7a0](https://github.com/Forgeshelf/forgeshelf/commit/eede7a0b39fb608f18822e6372b2683285294124))
* **forge:** refuse a proxy given by address as a destination ([02df3dd](https://github.com/Forgeshelf/forgeshelf/commit/02df3dd9e950bd113a08f172fbc93c28d560cf7d))
* **forge:** refuse numeric spellings of a proxy's IPv4 address ([5455c04](https://github.com/Forgeshelf/forgeshelf/commit/5455c0477f66f0613f689404ca03ee454e0afeee))
* **forges:** retry a forge update at startup only after a lost race ([4a94fb7](https://github.com/Forgeshelf/forgeshelf/commit/4a94fb718d596cec398dd5d5658548f36aed033c))
* **forges:** retry a forge update once at startup ([aca8f7a](https://github.com/Forgeshelf/forgeshelf/commit/aca8f7a33b3714bdd27b4a27739b595ae04493c2))
* **http:** check the forges against the forge proxy reliably at startup ([2098e0a](https://github.com/Forgeshelf/forgeshelf/commit/2098e0af9b194d706baa36176620794f51a341b7))
* **http:** explain why a notification proxy setting is refused ([1985379](https://github.com/Forgeshelf/forgeshelf/commit/1985379e5b619117abda7f84cef913d4dc92ae66))
* **http:** mask encoded password parameter names and values up to the next & ([353c85e](https://github.com/Forgeshelf/forgeshelf/commit/353c85e590246f8736c63a77d9bedf755115fb9b))
* **http:** never show credentials of a malformed URL ([5b423fd](https://github.com/Forgeshelf/forgeshelf/commit/5b423fd8aaef54b7328c6e4ec09d2047f6625ff8))
* **http:** redact URLs without over-masking or leaking ([89a3f2a](https://github.com/Forgeshelf/forgeshelf/commit/89a3f2a1beaa5d796efad304b9ea5ad423ac1f19))
* **http:** refuse to start with a forge on the forge proxy's own host ([3e0753f](https://github.com/Forgeshelf/forgeshelf/commit/3e0753fb7f06815ecfbb205ceb2b401c98582a05))
* **http:** send notifications through the guard's proxy setting ([01ce169](https://github.com/Forgeshelf/forgeshelf/commit/01ce1695c1d6532580690939e9bab92972e09e66))
* **repos:** keep the source order for icons ([5ffa5d0](https://github.com/Forgeshelf/forgeshelf/commit/5ffa5d0177ace355692476302a22bc79e811d4a4))
* **repos:** prefer the shelf asset whose origin verified the cached file ([4c3359b](https://github.com/Forgeshelf/forgeshelf/commit/4c3359b459cc9e4ee2da15698ada60a3daa3aff5))
* **sources:** change privacy in the same transaction as the update ([97cc28e](https://github.com/Forgeshelf/forgeshelf/commit/97cc28e65acfcdcc84276e217f5852bee59b04bd))


### Performance

* **forge:** look the proxy's name and the destination up together ([9ce62c1](https://github.com/Forgeshelf/forgeshelf/commit/9ce62c1db217f93b1c2eeff76d300b978ebde2f3))

## [0.6.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.5.1...v0.6.0) (2026-12-24)


### ⚠ BREAKING CHANGES

* **recipes:** upgrading Forgeshelf builds every recipe's kept releases again with a new package revision (`1.2.3-2` after `1.2.3-1`), and clients upgrade to them: expect a round of builds after the upgrade and an update of every package built from a recipe.
* **recipes:** on a host where /var/lib/forgeshelf belongs to the forgeshelf account, the markers older packages left there are dropped: a package removed (not purged) by an older build and installed again enables its service again if its recipe says so, and a recipe that dropped its service no longer stops the one an older build installed.
* **recipes:** packages built by Forgeshelf keep their markers in /var/lib/forgeshelf-packages instead of /var/lib/forgeshelf. Packages already installed are migrated on their next upgrade or reinstall. On a host where /var/lib/forgeshelf belongs to the forgeshelf account (the server is installed there), a Debian package removed while its service was enabled is no longer enabled again when installed again: enable it by hand. Installing stops if /var/lib/forgeshelf-packages exists but is not a directory of root's alone. Packages built before keep their scripts until they are built again (a new release or a recipe change).
* **notifications:** `/api/v1/notifications` lists ntfy servers as scheme, host and port only. Editing a channel whose stored server has credentials requires its topic again and drops its token unless a new one is sent.
* **config:** the server refuses to start when an entry of FORGESHELF_NOTIFY_ALLOWED_HOSTS has a port, a range, a wildcard or a URL instead of a host name or an IP address.
* **notifications:** an ntfy server with credentials, a path or a query is refused when a channel is saved; such channels keep delivering until they are edited.
* **notifications:** ntfy channels returned by `/api/v1/notifications` no longer carry `topic`; `topic` becomes optional on `PUT`, where leaving it out keeps the stored topic.
* **notifications:** `GET /api/v1/notifications` and the channel returned by `POST`/`PUT` show webhook URLs without path, query or credentials (`https://hooks.slack.com/…`); `url` becomes optional on `PUT`, where leaving it out keeps the stored URL.
* **notifications:** webhook and ntfy channels can no longer reach internal addresses (loopback, private, link-local, or names resolving only to them) unless their host is listed in FORGESHELF_NOTIFY_ALLOWED_HOSTS; redirects are no longer followed; deliveries ignore HTTP_PROXY and HTTPS_PROXY (set FORGESHELF_NOTIFY_PROXY instead); connection failures are reported as a generic error.
* **notifications:** `PUT /api/v1/notifications/{id}` drops the stored webhook secret or ntfy token when the webhook URL, or the ntfy server or topic, changes and the request does not send a new one.
* **metrics:** the server no longer starts when FORGESHELF_METRICS_TOKEN is blank (spaces only) or when FORGESHELF_METRICS_TOKEN_FILE names an empty file; set a token or leave both unset.
* **sources:** after upgrading, existing sources of repositories the forge does not report public are private: they leave the default shelves and their /gh/ repositories. Set public again the ones whose packages every shelf may publish.
* **shelves:** shelf administrators without maintain on the instance can no longer add private sources to public shelves nor make public a shelf that lists private sources.
* **sources:** a source created without "private" is public only when its forge reports the repository public.
* **metrics:** without FORGESHELF_METRICS_TOKEN, the forgeshelf_published_* series of private shelves are no longer reported; set the token and configure Prometheus to send it to get them back.
* **sources:** a new source whose repository is private, or whose visibility the forge cannot report, is no longer published by the default shelves nor at /gh/; set "private": false to publish it there. Existing sources stay public: mark private the sources of private repositories after upgrading.
* **sources:** maintainers of a single source can no longer change its owner or repo; an instance maintainer (or the recipe writer, when the source has a recipe) must do it.
* **cache:** downloads are spooled in FORGESHELF_SPOOL_DIR (spool next to the cache directory by default, on the data volume) instead of the system temporary directory, and the server refuses to start when it cannot create and lock it. A cache miss answers 503 with Retry-After when no download slot frees up within 5 seconds, when its client address already runs FORGESHELF_MAX_DOWNLOADS_PER_CLIENT downloads, or when the download would leave less than FORGESHELF_MIN_FREE_SPACE free.
* **formats:** .deb packages whose control file repeats a field are refused as invalid.
* **sync:** release assets whose name holds a control character, a `/` or a `\`, or starts with a dot, are no longer stored nor published.
* **shelves:** POST /api/v1/shelves answers 400 to a slug starting with gh-. New source shelves get a slug ending with a hash; existing ones keep theirs.
* **formats:** Arch and Alpine packages whose name, version or architecture holds characters their format does not allow are refused as invalid, and every Arch and Alpine package is indexed again after the upgrade.
* **docker:** the web port of the compose files is only published on the loopback. A TLS proxy on another host needs WEB_BIND set to the address it connects to, and WEB_TRUSTED_PROXIES set to its exact address. A TLS proxy in another container that reached the host's bridge address (172.17.0.1, host.docker.internal) must join the compose network and proxy to web:8081, or WEB_BIND must be set to an address it reaches.
* **auth:** with an https:// FORGESHELF_PUBLIC_URL, the session and sign-in state cookies are Secure, so signing in over plain http:// (directly on the web port, other than localhost) no longer works.
* **docker:** the web container believes X-Forwarded-For only from WEB_TRUSTED_PROXIES, private ranges by default: a TLS proxy on another host with a public address is not believed until WEB_TRUSTED_PROXIES names it.
* **auth:** with FORGESHELF_TRUSTED_PROXY, only the right-most X-Forwarded-For entry gives the client address; Forwarded and X-Real-IP are ignored. A proxy that only sets those, or a CDN in front of the proxy without the client address restored (nginx real_ip), makes every client share one throttling bucket.
* **forge:** a forge whose configured address redirects to another port or scheme of its host, such as an http:// address redirecting to

### Features

* **cache:** configure the downloads one origin runs at once ([a8f0127](https://github.com/Forgeshelf/forgeshelf/commit/a8f012769e5942ee3de3c95ae0bae4d47513db56))
* **recipes:** show why a recipe that no longer validates is not built ([f09b16c](https://github.com/Forgeshelf/forgeshelf/commit/f09b16c1ddecd0f31afea21a2fcc630f9b2e111b))
* **users:** let administrators clear an account's failed sign-ins ([0328317](https://github.com/Forgeshelf/forgeshelf/commit/0328317ad185900fe6b0edbda1104f02e519b81d))


### Bug Fixes

* **auth:** bound the addresses vouched for per account ([433952e](https://github.com/Forgeshelf/forgeshelf/commit/433952e74f681c1f47b124479573c2eb720d0901))
* **auth:** bound the directory entries with names, least recent first ([437d073](https://github.com/Forgeshelf/forgeshelf/commit/437d07352df4460976edff3276c379345824785a))
* **auth:** clear the other names of a directory entry on unlock ([d286c36](https://github.com/Forgeshelf/forgeshelf/commit/d286c36dc2f25bfd4272d7117597f15b4f64a7a1))
* **auth:** count a sign-in attempt before checking its password ([bb9bc48](https://github.com/Forgeshelf/forgeshelf/commit/bb9bc483f06545f4dc948200337013d193103184))
* **auth:** count an entry's refusal against the address, not the name ([c26263c](https://github.com/Forgeshelf/forgeshelf/commit/c26263c69d27bd489a680d3567d55c23d8a22826))
* **auth:** evict throttle keys one by one instead of clearing them all ([ecd3099](https://github.com/Forgeshelf/forgeshelf/commit/ecd309988cbbacef8cf35f263d1559a11e6da427))
* **auth:** harden login throttling, client address and session cookies ([ef9df47](https://github.com/Forgeshelf/forgeshelf/commit/ef9df478a14cacb96a0130f408e5b19f5dac3dea))
* **auth:** keep a known address clear of its /48 neighbours' failures ([7ed4805](https://github.com/Forgeshelf/forgeshelf/commit/7ed4805dbf27d2cd81ac9a354f79807901e81c61))
* **auth:** keep a locked directory entry's names in use ([875b691](https://github.com/Forgeshelf/forgeshelf/commit/875b691aa476b85140cb819b7b26807831c709a9))
* **auth:** keep failures from other addresses from locking an account ([ea2c533](https://github.com/Forgeshelf/forgeshelf/commit/ea2c533b19a4dd927315e6c870827692a7e38f4f))
* **auth:** lower the per-account cap and count IPv6 clients per /48 ([e19c777](https://github.com/Forgeshelf/forgeshelf/commit/e19c77712042300f32df25a3a2bc1e840a32fd25))
* **auth:** mark cookies Secure when the public URL is https ([d5ca23c](https://github.com/Forgeshelf/forgeshelf/commit/d5ca23ca730bb1308b7c76941c1ffdc60315222f))
* **auth:** refuse over-long user names before throttling them ([6bf92d8](https://github.com/Forgeshelf/forgeshelf/commit/6bf92d89ed6aac0196594c654061b13ecccc5a43))
* **auth:** remember the names typed last for a directory entry ([60aa551](https://github.com/Forgeshelf/forgeshelf/commit/60aa5518f523725282556f93aa08cde41dc44ce9))
* **auth:** take the client address from the proxy's own X-Forwarded-For entry ([4294278](https://github.com/Forgeshelf/forgeshelf/commit/4294278ac96805267c41a2591fa9f804cd6ac6be))
* **auth:** throttle IPv6 clients per /64 network ([043dc8a](https://github.com/Forgeshelf/forgeshelf/commit/043dc8afab6c96f6943115c826cd380ef53c44e4))
* **auth:** weigh throttle keys by their limit when evicting ([ca74899](https://github.com/Forgeshelf/forgeshelf/commit/ca748997c6b2be471a25a96aceeb1899f8e65586))
* **built:** read only built package keys from the store ([4eb97c7](https://github.com/Forgeshelf/forgeshelf/commit/4eb97c7a26ab4cf56bcb88a938bb76aaa8f4b1c0))
* **cache:** add our own write time back to a download's time ([a25789d](https://github.com/Forgeshelf/forgeshelf/commit/a25789d6bfc15267d7b397af04b3eeff462e9150))
* **cache:** blame the forge for a capped download's end unless we took a window ([ed602b9](https://github.com/Forgeshelf/forgeshelf/commit/ed602b9d10cdb5d552854e11bf2e04c2451c91a3))
* **cache:** bound concurrent downloads, their spool space and their time ([100f11e](https://github.com/Forgeshelf/forgeshelf/commit/100f11eb965aca50993946fb8720ae3afeb0aa17))
* **cache:** bound the downloads one origin has running at once ([cf3ad37](https://github.com/Forgeshelf/forgeshelf/commit/cf3ad378dfb7e3c3f8664ef703d1a73856f01594))
* **cache:** bound the removals of partial blobs waiting on the store ([3828cb4](https://github.com/Forgeshelf/forgeshelf/commit/3828cb447c5bb3b08d129c6c9b5dd43e492fd38d))
* **cache:** bound what untrusted upstream files can cost ([aa6b403](https://github.com/Forgeshelf/forgeshelf/commit/aa6b403f42712f423aaef6ff43125661e62c8273))
* **cache:** check a file's backoff again before registering its download ([dcb022f](https://github.com/Forgeshelf/forgeshelf/commit/dcb022f31432d414c0109a6c3cc61ed692317a40))
* **cache:** check a file's backoff only when there is nothing to join ([3f09c2c](https://github.com/Forgeshelf/forgeshelf/commit/3f09c2cf9023974acdbd9582f6587cb353c8d3d6))
* **cache:** count an evicted file only once the store deleted it ([8c009df](https://github.com/Forgeshelf/forgeshelf/commit/8c009dff0f71501dd433e64af2c72fcd8fa10524))
* **cache:** do not retry at once a download given up for its pace ([c4068da](https://github.com/Forgeshelf/forgeshelf/commit/c4068dadfbf3445bc3e086a1a5cf0ed77a7fbee2))
* **cache:** download each origin's copy of a file on its own ([51a2917](https://github.com/Forgeshelf/forgeshelf/commit/51a2917631f89b82fda54eec20798abefb8098f3))
* **cache:** forget a cache entry only if it still names the blob ([6deb607](https://github.com/Forgeshelf/forgeshelf/commit/6deb607158e83d7b28716eeb042c0c221aa22a59))
* **cache:** forget a download whose task ends abnormally ([8c700be](https://github.com/Forgeshelf/forgeshelf/commit/8c700be5131e1ae613a2edf669bcce211f1abbbf))
* **cache:** give the opening of a download one pace window ([399f593](https://github.com/Forgeshelf/forgeshelf/commit/399f5939a299aa232b4639e335431dab71db6dbd))
* **cache:** give up a download whose pace cannot bring the rest in time ([7af6cf4](https://github.com/Forgeshelf/forgeshelf/commit/7af6cf48bb1ce4a5ed46c7ad258d251d698f126b))
* **cache:** give up at once a download its pace falls far short of ([d006762](https://github.com/Forgeshelf/forgeshelf/commit/d0067628fa29162c01539fb191fdd3ab4857f6ed))
* **cache:** hold back only the end of the file until it is verified ([c356745](https://github.com/Forgeshelf/forgeshelf/commit/c356745797fe95b5960c4639998ee5a934177b2f))
* **cache:** hold back the last byte until the download is verified ([67265b2](https://github.com/Forgeshelf/forgeshelf/commit/67265b224d7d4805a2b3e054f4d3e586d488cbe2))
* **cache:** join a download started meanwhile when there is no room ([b850e2c](https://github.com/Forgeshelf/forgeshelf/commit/b850e2cbec6329c796c2f7f4129ab27871d843a3))
* **cache:** judge a download's reach on its average pace, twice in a row ([55fd1bc](https://github.com/Forgeshelf/forgeshelf/commit/55fd1bce7467e47e1a221e6ddecfc573729f5bef))
* **cache:** keep evicting when the store refuses a delete ([6897f78](https://github.com/Forgeshelf/forgeshelf/commit/6897f783cadeeaf18b7e78412a978929d99ad2bb))
* **cache:** keep spool file operations off the runtime's workers ([5978ea3](https://github.com/Forgeshelf/forgeshelf/commit/5978ea3b9b298b3e19e31416a6c4f9bf8de71b75))
* **cache:** keep store errors of a download out of client responses ([8d7d545](https://github.com/Forgeshelf/forgeshelf/commit/8d7d54586360f9b31590b2b6a05ad59f86abc3d7))
* **cache:** keep the janitor going when the sweep cannot list ([fb6a66c](https://github.com/Forgeshelf/forgeshelf/commit/fb6a66c1c806607eaeb99853b5d6182772f99700))
* **cache:** keep the store writer out of the opening's time ([4d7d71e](https://github.com/Forgeshelf/forgeshelf/commit/4d7d71e31d64bd2c73e3fcdaefc11bcba5b1bf38))
* **cache:** never follow another source's download in flight ([beb668c](https://github.com/Forgeshelf/forgeshelf/commit/beb668c02ff7f4d0b1ac8488745543edb7ab88db))
* **cache:** never wait on the store before ending a download ([47667a6](https://github.com/Forgeshelf/forgeshelf/commit/47667a6c2266fc37faca5691c41798ce3c70a082))
* **cache:** open downloads in their own task ([bb117ac](https://github.com/Forgeshelf/forgeshelf/commit/bb117aca8e5f46abf7818f73e95ddb84be9be115))
* **cache:** report a vanished download task as an internal error ([578991b](https://github.com/Forgeshelf/forgeshelf/commit/578991b6e5cbc156c64620107c169d6fb4eea6f1))
* **cache:** scope downloads per source and keep store failures internal ([8a0bf84](https://github.com/Forgeshelf/forgeshelf/commit/8a0bf84ad814fb54c3a76950cbafb5ea66199feb))
* **cache:** sweep the blobs of downloads cut short ([120041d](https://github.com/Forgeshelf/forgeshelf/commit/120041d0535509d6e5f5cec1eb552b3dcddf2c9a))
* **config:** refuse `\` and `%` in FORGESHELF_NOTIFY_ALLOWED_HOSTS ([bea68de](https://github.com/Forgeshelf/forgeshelf/commit/bea68dec806be844751a2701316f6e09085d7feb))
* **config:** refuse malformed FORGESHELF_NOTIFY_ALLOWED_HOSTS entries ([a224c43](https://github.com/Forgeshelf/forgeshelf/commit/a224c4332f7774bd5bbce07ab58f48c8b78326ce))
* **core:** hide webhook paths and ntfy topics from Debug output ([03fbaae](https://github.com/Forgeshelf/forgeshelf/commit/03fbaaeb1ff1d78e43b0a9551b450a79dc7ab3b3))
* **deps:** Update Rust crate rustix (1.1.4 → 1.1.6) [SECURITY] ([257653f](https://github.com/Forgeshelf/forgeshelf/commit/257653fda8dca47ca72dafaace91ca345fa3b33f))
* **deps:** Update Rust crate rustix (1.1.4 → 1.1.6) [SECURITY] ([12e3e63](https://github.com/Forgeshelf/forgeshelf/commit/12e3e6350ec33855db100f2643d03665874ca72f))
* **deps:** Update Rust crates ([8e84047](https://github.com/Forgeshelf/forgeshelf/commit/8e8404739a116314ca1541215bdf5321ec54dd31))
* **deps:** Update Rust crates ([5a58a30](https://github.com/Forgeshelf/forgeshelf/commit/5a58a308bba605ad6e070754c6214b0de42b7b72))
* **deps:** Update Rust crates ([8781e85](https://github.com/Forgeshelf/forgeshelf/commit/8781e8567320007e9064edb0a7298599004b1568))
* **docker:** pass the real client address through the web container ([750db24](https://github.com/Forgeshelf/forgeshelf/commit/750db248645342ddf81117896a0705e73f786bda))
* **docker:** publish the web port on the loopback by default ([51b6214](https://github.com/Forgeshelf/forgeshelf/commit/51b6214b56390c137727cc3a85ff97049db7238c))
* **forge:** accept the other file routes of a project, and refresh its id in place ([4a0507b](https://github.com/Forgeshelf/forgeshelf/commit/4a0507bd768ced2ce30106b511ccbcac9d8fc367))
* **forge:** compare scheme, host and port to route credentials to a forge ([c0ab9c5](https://github.com/Forgeshelf/forgeshelf/commit/c0ab9c5642e4ddfcae74b9417cbf91bc4800ce06))
* **forge:** count Forgejo repositories of non-public owners as private ([da4fca9](https://github.com/Forgeshelf/forgeshelf/commit/da4fca9c563b45fa6e42ba814395b192aeabf980))
* **forge:** exempt only the forge's origin from the internal-address check ([41f846d](https://github.com/Forgeshelf/forgeshelf/commit/41f846d3eda7f4cfc911af5aeea7b60a20051695))
* **forge:** fetch assets through their source's forge and repository ([94885fa](https://github.com/Forgeshelf/forgeshelf/commit/94885fae5f88e2829f7d98177a05a8cd012a9a77))
* **forge:** judge links to the forge's host elsewhere on their addresses ([4fdd2cc](https://github.com/Forgeshelf/forgeshelf/commit/4fdd2cc0d700d5440757185e72b7f6d8df4f8f62))
* **forge:** keep forge credentials off a range reader's resolved URL ([9c5332d](https://github.com/Forgeshelf/forgeshelf/commit/9c5332d80cb09df78e70068e9775895c76d72738))
* **forge:** refuse query strings holding a semicolon ([71e7ded](https://github.com/Forgeshelf/forgeshelf/commit/71e7dede620fe267fdc8d957835def11c45ad68a))
* **forge:** send the token to release file routes only ([220283e](https://github.com/Forgeshelf/forgeshelf/commit/220283e32715e9c8428e25973d537c04a76666a2))
* **forge:** stop asking the default forge for any repository's visibility ([4efa6c7](https://github.com/Forgeshelf/forgeshelf/commit/4efa6c756bd343420db7bee85f592d903bdc84f8))
* **forge:** tell an absolute host name from the forge's own ([6d65305](https://github.com/Forgeshelf/forgeshelf/commit/6d653050388abba0969ee3ec195dda4263553fd3))
* **forge:** word the forge host refusal neutrally and pin the anonymous guard ([4e9c330](https://github.com/Forgeshelf/forgeshelf/commit/4e9c330e9f8cbf38a229695cb103722997aee66f))
* **formats:** bound the strings an APK manifest can make the parser decode ([7746d38](https://github.com/Forgeshelf/forgeshelf/commit/7746d38ff0e48bc0690259d8678e9db7364cba38))
* **formats:** reject deb control files repeating a field ([a8662a2](https://github.com/Forgeshelf/forgeshelf/commit/a8662a272848185a93ed16460f15746a633f2041))
* **formats:** validate Arch and Alpine package names, versions and architectures ([5d9d65f](https://github.com/Forgeshelf/forgeshelf/commit/5d9d65f7d4b89419dc51395053ba40e9b7864eb4))
* **gitlab:** parse release URLs once, and read the registry of the source ([42d58c0](https://github.com/Forgeshelf/forgeshelf/commit/42d58c0d9cce8458181fc6410948f1fd614e6bbc))
* **guard:** bound the destination lookups made up front ([876b874](https://github.com/Forgeshelf/forgeshelf/commit/876b87470dd0b14ee6a0804494157db44a54ec10))
* **guard:** give deliveries lookup slots of their own ([8f356e7](https://github.com/Forgeshelf/forgeshelf/commit/8f356e7569fbc48388cda396e2dc6dab7b2becd5))
* **guard:** judge NAT64 addresses by their IPv4, refuse SIIT, Teredo and 100::/64 ([9d8fd9c](https://github.com/Forgeshelf/forgeshelf/commit/9d8fd9c7393830c06a7d1d79a70e578f8da2c5dd))
* **guard:** match allowed hosts whatever their spelling ([8c93a12](https://github.com/Forgeshelf/forgeshelf/commit/8c93a1291327d161dec58d75820011fdc67641b8))
* **guard:** treat benchmarking, ORCHID, documentation and SRv6 ranges as internal ([41045aa](https://github.com/Forgeshelf/forgeshelf/commit/41045aaec5ac9ee5be86170774ee8556aadbb66e))
* **guard:** treat more IPv6 ranges as internal ([766c6b8](https://github.com/Forgeshelf/forgeshelf/commit/766c6b8b08dc7ed0f610952b361a47b86c59af8d))
* **icons:** bound icon extraction and remember its outcomes ([4f1bbf1](https://github.com/Forgeshelf/forgeshelf/commit/4f1bbf1cb20b4f6f21940861e017b0c36da6315b))
* **icons:** round the Retry-After of a failed icon up ([3847719](https://github.com/Forgeshelf/forgeshelf/commit/3847719435e323cc1d2448fc6d7baa8e079992cc))
* **icons:** send Retry-After with a busy icon on the API ([4c68460](https://github.com/Forgeshelf/forgeshelf/commit/4c68460dbbd7b8b962c880d1dab7f27ccaeb0ef0))
* **icons:** tell when a failed icon is worth asking for again ([f89983b](https://github.com/Forgeshelf/forgeshelf/commit/f89983bad1e2ad15ae4cad5ec32bf4f735421479))
* **index:** keep headers of claimed digests per source ([7676727](https://github.com/Forgeshelf/forgeshelf/commit/7676727b7d6cc2828b6ba8800bc34e9adad0bdb9))
* **index:** parse every source's packages from its own files ([773aa22](https://github.com/Forgeshelf/forgeshelf/commit/773aa22a90a4735a8af892357ae85b86bf9a8425))
* **ldap:** count a sign-in refused at the directory entry ([9d0e423](https://github.com/Forgeshelf/forgeshelf/commit/9d0e4234ff340b093eae82cd2f4f13527686da0b))
* **ldap:** record a directory success only for an accepted account ([cb8bdca](https://github.com/Forgeshelf/forgeshelf/commit/cb8bdcac00c51ce7155b45929cfd80a9245b3079))
* **ldap:** throttle directory sign-ins per directory entry ([c0df005](https://github.com/Forgeshelf/forgeshelf/commit/c0df005dabd43fddbe428f1336e99ba6a184a46f))
* **metrics:** protect /metrics and hide the slugs of private shelves ([253c963](https://github.com/Forgeshelf/forgeshelf/commit/253c9634ba59ee5e65e69fb912ff62bd8326f6c8))
* **metrics:** refuse a blank FORGESHELF_METRICS_TOKEN ([acee3b4](https://github.com/Forgeshelf/forgeshelf/commit/acee3b42bd6240d00c4d24a9a0ff0d1c7c9ebd24))
* **metrics:** refuse an empty FORGESHELF_METRICS_TOKEN_FILE ([c31efcf](https://github.com/Forgeshelf/forgeshelf/commit/c31efcff51aa52aa8e7fc87244762682312e8451))
* **notifications:** accept ntfy servers with several trailing slashes ([6c713da](https://github.com/Forgeshelf/forgeshelf/commit/6c713da127cb684d6df800db0a502f2dbda8d430))
* **notifications:** check the length of destination URLs once normalised ([ee46e78](https://github.com/Forgeshelf/forgeshelf/commit/ee46e78542e14350ffd8d48ab12a9680d6907554))
* **notifications:** do not allow the proxy's host as a destination ([3eb38b9](https://github.com/Forgeshelf/forgeshelf/commit/3eb38b988646beaa97cc0cc40f50e4cae7f98887))
* **notifications:** drop the stored secret when the destination changes ([65393e5](https://github.com/Forgeshelf/forgeshelf/commit/65393e597d7b8255ac98e4b4d5bc55051aa9335a))
* **notifications:** keep deliveries off internal addresses ([d2492f3](https://github.com/Forgeshelf/forgeshelf/commit/d2492f3a6aa9f813571a4eec1a36b96a3f9352d8))
* **notifications:** keep deliveries off the bounded lookups ([9fd9d68](https://github.com/Forgeshelf/forgeshelf/commit/9fd9d687fce357ee8f4030eb882b7b823460dde6))
* **notifications:** keep the topic of ntfy servers stored another way ([86b845c](https://github.com/Forgeshelf/forgeshelf/commit/86b845ce898386214cc62af854169a162db9a094))
* **notifications:** list ntfy servers without their credentials ([e0a5a43](https://github.com/Forgeshelf/forgeshelf/commit/e0a5a434e709a30726ed12e6dfe26da6e891417e))
* **notifications:** list webhook URLs without their path ([edefa56](https://github.com/Forgeshelf/forgeshelf/commit/edefa565fd32ccc1aecb9d3c8bc95f7ffbeebebc))
* **notifications:** never list ntfy topics ([109a3fb](https://github.com/Forgeshelf/forgeshelf/commit/109a3fbc68599aa7d83996bb9e38c57fc938313c))
* **notifications:** protect channel secrets and refuse internal destinations ([f7c5fa5](https://github.com/Forgeshelf/forgeshelf/commit/f7c5fa508fc9ee715f69e59f05b2ec67269672fb))
* **notifications:** refuse credentials, path and query in the ntfy server ([00b939a](https://github.com/Forgeshelf/forgeshelf/commit/00b939a88ae1fdab70d19c6a8baa79ca4fbf5ea7))
* **notifications:** require the ntfy topic when the server changes ([358d334](https://github.com/Forgeshelf/forgeshelf/commit/358d334dcb1686c7e73dbd03737bf643c3041181))
* **notifications:** run test deliveries on the lookup slots of saves ([f033fe9](https://github.com/Forgeshelf/forgeshelf/commit/f033fe90b52d4f40f06e22f32cca8b51743f60be))
* **notifications:** store destination URLs as parsed ([b01e216](https://github.com/Forgeshelf/forgeshelf/commit/b01e216ea8fded6271ade37d610513a25e43441c))
* **recipes:** add the publication floor column only once ([df2c714](https://github.com/Forgeshelf/forgeshelf/commit/df2c7145709bfef18c3e283065f892185f580e6a))
* **recipes:** build no recipe that no longer validates ([c5ad856](https://github.com/Forgeshelf/forgeshelf/commit/c5ad8561a0b700c816cd3f10ad2ef1b4ee26afd8))
* **recipes:** build recipe packages again for the new maintainer scripts ([d4d6c36](https://github.com/Forgeshelf/forgeshelf/commit/d4d6c36c1482e0c123563f8ee4c31cb8477be79c))
* **recipes:** check the state directory before removing markers ([d7d53cb](https://github.com/Forgeshelf/forgeshelf/commit/d7d53cb6cf9151bfc803e09210db143a2e119e28))
* **recipes:** keep built packages any format's kept snapshot lists ([0baa9c0](https://github.com/Forgeshelf/forgeshelf/commit/0baa9c065f1c8b621e6c6bb491b1b7c409890d60))
* **recipes:** keep maintainer-script markers in a directory of root's ([ae896e7](https://github.com/Forgeshelf/forgeshelf/commit/ae896e79435f05b0ae53e41c4d82732b58d3529c))
* **recipes:** keep maintainer-script markers in a root-only directory ([588d421](https://github.com/Forgeshelf/forgeshelf/commit/588d4216a042c9e6c616eea26adc95ad4d858c20))
* **recipes:** match published packages with the recipe as stored ([48bbfa2](https://github.com/Forgeshelf/forgeshelf/commit/48bbfa227307c63b9c697a5dd3848eaf3b2e5821))
* **recipes:** name the sources whose own headers carry a package name ([cd2e46b](https://github.com/Forgeshelf/forgeshelf/commit/cd2e46b3608dd1d79ddf802dc85b7ad29a843efc))
* **recipes:** never publish again what a recipe built while invalid ([c7feb54](https://github.com/Forgeshelf/forgeshelf/commit/c7feb54dcb3d6a3a0feb83211fc4fddaff41ee6b))
* **recipes:** publish nothing built before the upgrade until it is rebuilt ([60fe456](https://github.com/Forgeshelf/forgeshelf/commit/60fe456a36b59511115aac7a75b97a27fa70f2c1))
* **recipes:** read snapshot indexes one blob at a time, bounded ([b063d3a](https://github.com/Forgeshelf/forgeshelf/commit/b063d3ad42824068a2566c170006306be15e1f58))
* **recipes:** rebuild every recipe's newest release first after an upgrade ([b556fb8](https://github.com/Forgeshelf/forgeshelf/commit/b556fb88dff64371c6598dacca4ebab57d6e2838))
* **recipes:** refuse a marker that is a link ([cf5d278](https://github.com/Forgeshelf/forgeshelf/commit/cf5d278f0f79e0ee15b60413616fd193c534e13c))
* **recipes:** refuse a marker that is a link when reading it too ([e81f566](https://github.com/Forgeshelf/forgeshelf/commit/e81f566c7f7f138ce9fc8685d3f933cd7faeeec0))
* **recipes:** refuse reserved names through the package's user stem ([52cd25d](https://github.com/Forgeshelf/forgeshelf/commit/52cd25d5f0d29893f151da470626b37ba0743297))
* **recipes:** reserve the forgeshelf-packages name ([ec0025e](https://github.com/Forgeshelf/forgeshelf/commit/ec0025eb5e18e7690b194789e2cfed634c1ed15f))
* **recipes:** run m0022 in a transaction ([d971648](https://github.com/Forgeshelf/forgeshelf/commit/d971648a0d36e3de0a431c28ff99fcbafb192eb1))
* **recipes:** take the installed unit for seen only on an upgrade ([c534d53](https://github.com/Forgeshelf/forgeshelf/commit/c534d53aa9d1b1786d1e36b0ac6844cf2fafd23f))
* **recipes:** trust an older package's seen marker only from root ([9708c14](https://github.com/Forgeshelf/forgeshelf/commit/9708c1453cbdcaa3d648a5e80e36e7cd341bd0f1))
* **recipes:** withdraw the packages of a recipe that no longer validates ([38b2787](https://github.com/Forgeshelf/forgeshelf/commit/38b27871e79a9a36b874ec9f47c9850992626562))
* **shelves:** keep source shelf slugs distinct and their creation isolated ([c492abb](https://github.com/Forgeshelf/forgeshelf/commit/c492abb0c4a65adffd0f852485fbc21adde6d58f))
* **shelves:** refuse the files of a private source in its own /gh/ shelves ([3b06076](https://github.com/Forgeshelf/forgeshelf/commit/3b0607663f6b2124ee8aa7da0af8aeab7f137ba6))
* **shelves:** require instance maintain to publish a private source anonymously ([1935c7f](https://github.com/Forgeshelf/forgeshelf/commit/1935c7f7a5b734a98f7c6df689f881cb32dd6c7a))
* **sources:** check existing sources once for private repositories ([d5ef3cc](https://github.com/Forgeshelf/forgeshelf/commit/d5ef3cca88c8caf66fe02eac09cfe28f83d4acdb))
* **sources:** clear a republication mark only as it was read ([eb0577e](https://github.com/Forgeshelf/forgeshelf/commit/eb0577e9dec92dc1aafcbd80c2f2b13b6a8c3d1c))
* **sources:** delete the /gh/ shelves of private sources at every start ([a46b1a3](https://github.com/Forgeshelf/forgeshelf/commit/a46b1a377344386edae219b7fb019f2c24b3f4f4))
* **sources:** fail closed when a repository's visibility is unknown ([e6c7437](https://github.com/Forgeshelf/forgeshelf/commit/e6c7437bb7d1b21061eb2c12760c225b71a6ea5c))
* **sources:** keep private repository content to its audience ([d2bcb39](https://github.com/Forgeshelf/forgeshelf/commit/d2bcb39f5f74503a44622ebae12b6b6d23e994ff))
* **sources:** keep private sources out of shared shelves ([7fd4191](https://github.com/Forgeshelf/forgeshelf/commit/7fd41919417b13917910818cd2f1d5c3890a61a6))
* **sources:** never make a private source public by moving it ([87ce14d](https://github.com/Forgeshelf/forgeshelf/commit/87ce14d6c1b3ed4c3cdaf80a30b5b7c23915a2c8))
* **sources:** publish after a source is made private even if the marks cannot be read ([e3ee1e2](https://github.com/Forgeshelf/forgeshelf/commit/e3ee1e21157570b47a630962fba7c8eedb6b47e7))
* **sources:** publish again until no public index lists a private source ([3a91a65](https://github.com/Forgeshelf/forgeshelf/commit/3a91a654b5cf9f3190c0ac351a4fa74aee701f4c))
* **sources:** publish before looking for shelves when a source is made private ([b794f42](https://github.com/Forgeshelf/forgeshelf/commit/b794f42108254c9f34296bbb7f8f7a7125bff66f))
* **sources:** publish before serving when the startup check makes sources private ([d8cbea7](https://github.com/Forgeshelf/forgeshelf/commit/d8cbea74868cda419d3a2ff4e1f46c77b6e83fb0))
* **sources:** require instance maintain to repoint a source ([48bcc34](https://github.com/Forgeshelf/forgeshelf/commit/48bcc348283a8b1dd6dc78a0346bce7398b94918))
* **sources:** tell republication marks apart with a generation counter ([6ec72e0](https://github.com/Forgeshelf/forgeshelf/commit/6ec72e03b533cd7abda6b435fd037e8d08dfb4ea))
* **sources:** write the private flag only when it changes, and republish at once ([3a5bf1b](https://github.com/Forgeshelf/forgeshelf/commit/3a5bf1b33c435c86a21c92ca593c9838181a5727))
* **sync:** skip assets whose names cannot become repository file names ([1bc3ecb](https://github.com/Forgeshelf/forgeshelf/commit/1bc3ecb4fa9cbbc7ed4d7012c6f88ff183ed53a8))
* **web:** show the forge's answer when a source moves to another repository ([cc5a5b1](https://github.com/Forgeshelf/forgeshelf/commit/cc5a5b1fbcdf6ca8a7e222cb54645c97e7d8801a))


### Performance

* **auth:** build the account's key prefix once when unlocking ([b7f8089](https://github.com/Forgeshelf/forgeshelf/commit/b7f808903382288b0831b8162867d5d068c8b75f))
* **auth:** unlock an account in a single pass over the throttle keys ([db6f909](https://github.com/Forgeshelf/forgeshelf/commit/db6f909dfe6aba803eaace8e8d6f2aa60bd3af5f))
* **recipes:** load each recipe's source and releases once per round ([c09f2f6](https://github.com/Forgeshelf/forgeshelf/commit/c09f2f65339dbae11aead65f0f014e6a7ede35cf))

## [0.5.1](https://github.com/Forgeshelf/forgeshelf/compare/v0.5.0...v0.5.1) (2026-12-20)


### Bug Fixes

* **deps:** Update Rust crate pgp (0.22.1 → 0.23.0) ([3d8957c](https://github.com/Forgeshelf/forgeshelf/commit/3d8957c1d86bd250195480c8432c037ffa97944d))
* **signing:** pass rand 0.10 generators to pgp 0.23 ([10c5197](https://github.com/Forgeshelf/forgeshelf/commit/10c5197b8f9b50c14103bc2ce8ff78f8f386e496))

## [0.5.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.4.0...v0.5.0) (2026-12-19)


### Features

* **recipes:** add uv to the catalog, checked by its GitHub attestations ([12bee8f](https://github.com/Forgeshelf/forgeshelf/commit/12bee8f3f14352440bfb5fd05245ac86bfd5e667))
* **recipes:** build Alpine packages with users, directories and OpenRC services ([2c392b0](https://github.com/Forgeshelf/forgeshelf/commit/2c392b06108bbebaf754a6c19f1763a46118d678)), refs [#50](https://github.com/Forgeshelf/forgeshelf/issues/50)
* **recipes:** check each input against its own checksum file ([f18e544](https://github.com/Forgeshelf/forgeshelf/commit/f18e5447f9916dce0e546fa8fefa01e2bd1c89e5)), refs [#48](https://github.com/Forgeshelf/forgeshelf/issues/48)
* **recipes:** scope asset patterns to package formats ([cdd7540](https://github.com/Forgeshelf/forgeshelf/commit/cdd754004d7d75366911be299947f8cbdd7f7fb1)), refs [#47](https://github.com/Forgeshelf/forgeshelf/issues/47)
* **recipes:** ship a catalog of tested recipes ([0fb8995](https://github.com/Forgeshelf/forgeshelf/commit/0fb899529b26155e45ca2520a474b6bff9c2e288)), refs [#51](https://github.com/Forgeshelf/forgeshelf/issues/51)
* **recipes:** verify GitHub attestations and keyless cosign signatures ([50ffbd3](https://github.com/Forgeshelf/forgeshelf/commit/50ffbd3f2641b31f66faee9d07d9f77b20af3cce)), refs [#49](https://github.com/Forgeshelf/forgeshelf/issues/49)
* **web:** add a source from the recipe catalog ([190dd48](https://github.com/Forgeshelf/forgeshelf/commit/190dd4802300bdb0d5de92aea79d2b79f2c054ff))
* **web:** drop the Alpine systemd warning from the recipe editor ([d49161c](https://github.com/Forgeshelf/forgeshelf/commit/d49161cf993f6da62175080325565c538914df18))
* **web:** edit GitHub attestation and keyless signature checks ([5258bed](https://github.com/Forgeshelf/forgeshelf/commit/5258bede71b73e202d88b9c65490ada08a08b5be))
* **web:** edit the formats of recipe asset patterns ([c3955d8](https://github.com/Forgeshelf/forgeshelf/commit/c3955d8915dbdcce290cbb9b73265d9dfa52bcba)), refs [#47](https://github.com/Forgeshelf/forgeshelf/issues/47)
* **web:** explain checksum file templates in the recipe editor ([c9d10fe](https://github.com/Forgeshelf/forgeshelf/commit/c9d10fe60c9dec4afaffe235f5fc5ae21baffa25))


### Bug Fixes

* **deps:** Update Rust crate ed25519-dalek (2.2.0 → 3.0.0) ([9cbbf0a](https://github.com/Forgeshelf/forgeshelf/commit/9cbbf0a5a5f200d53f0c7bedc49bf22bfbc0e632))
* **deps:** Update Rust crates ([06d40d8](https://github.com/Forgeshelf/forgeshelf/commit/06d40d87730bed53ff10aa92c296c8ad14131177))
* **deps:** Update Rust crates ([9364557](https://github.com/Forgeshelf/forgeshelf/commit/936455769997b353c8bd17651bf92f804909c962))

## [0.4.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.3.1...v0.4.0) (2026-12-16)


### Features

* build RPM packages and systemd services from recipes ([582ab65](https://github.com/Forgeshelf/forgeshelf/commit/582ab6508fb5fb9fa3852e6bc9d5c9200c5a22d3)), refs [#29](https://github.com/Forgeshelf/forgeshelf/issues/29)
* **core:** add recipes and keep the packages built from them ([14d35cd](https://github.com/Forgeshelf/forgeshelf/commit/14d35cdd3b2300ea4d98804158c4b3e5e1ceef21)), refs [#28](https://github.com/Forgeshelf/forgeshelf/issues/28)
* **http:** let the instance choose who writes recipes ([d69ae6b](https://github.com/Forgeshelf/forgeshelf/commit/d69ae6b2d17e60c9c054f902e4767523ae4c27b4)), refs [#28](https://github.com/Forgeshelf/forgeshelf/issues/28)
* preview recipes and warn about package names ([0b8442f](https://github.com/Forgeshelf/forgeshelf/commit/0b8442f1b1a2cbb5a7a82c0085b884a7c75e6b40)), refs [#30](https://github.com/Forgeshelf/forgeshelf/issues/30)
* **recipes:** build Arch Linux and Alpine packages, check upstream signatures ([a7f19c2](https://github.com/Forgeshelf/forgeshelf/commit/a7f19c2959bc5b5ab024200b0a7125556bd89d97))
* **sync:** build Debian packages from release binaries ([9f3a542](https://github.com/Forgeshelf/forgeshelf/commit/9f3a542fc08a3ba875d75df15bfc8975c5e01bb4)), refs [#28](https://github.com/Forgeshelf/forgeshelf/issues/28)
* **sync:** report build states and retry failed builds ([7acdf5a](https://github.com/Forgeshelf/forgeshelf/commit/7acdf5a02a2339461c6f1fcc81a0808181abf141)), refs [#30](https://github.com/Forgeshelf/forgeshelf/issues/30)
* **web:** edit Arch, Alpine and verify recipe fields, share recipes as YAML ([1961e11](https://github.com/Forgeshelf/forgeshelf/commit/1961e11ece64c19dacde2002e7332e2209daf6bc))
* **web:** edit recipes, preview them and follow builds on the source page ([36f199b](https://github.com/Forgeshelf/forgeshelf/commit/36f199ba97029a9fbdbd829f6e9de4b2eb1a98d6)), refs [#30](https://github.com/Forgeshelf/forgeshelf/issues/30)
* **web:** mark built packages on the source page ([bb27d2f](https://github.com/Forgeshelf/forgeshelf/commit/bb27d2ff469ac1664d9d1185dd94e16a273da749)), refs [#28](https://github.com/Forgeshelf/forgeshelf/issues/28)
* **web:** type recipe users, services and files ([b287c25](https://github.com/Forgeshelf/forgeshelf/commit/b287c253273b34a2cacac4ca8a6ab90e18718dc0)), refs [#29](https://github.com/Forgeshelf/forgeshelf/issues/29)


### Bug Fixes

* **deps:** Update Rust crate actix-cors (0.7.2 → 0.7.4) ([66477aa](https://github.com/Forgeshelf/forgeshelf/commit/66477aa1d7c3b0df330d2af858ab79fcf8956496))
* **e2e:** pin Playwright to the nixpkgs browsers' version ([c316896](https://github.com/Forgeshelf/forgeshelf/commit/c316896920523ecf4c39a9806f3394273ca4bd43))
* harden built packages after review ([4c4ab54](https://github.com/Forgeshelf/forgeshelf/commit/4c4ab541fbdb985978ec754ca523476637163b0e)), refs [#28](https://github.com/Forgeshelf/forgeshelf/issues/28)

## [0.3.1](https://github.com/Forgeshelf/forgeshelf/compare/v0.3.0...v0.3.1) (2026-12-14)


### Bug Fixes

* **deps:** bump ecdsa to 0.17.1 (RUSTSEC-2026-0675) ([df733b9](https://github.com/Forgeshelf/forgeshelf/commit/df733b9b564059f82f606131ebb28082cc9ae0bd))
* **deps:** Update Rust crate casbin (2.20.0 → 3.0.0) ([#26](https://github.com/Forgeshelf/forgeshelf/issues/26)) ([ec074ec](https://github.com/Forgeshelf/forgeshelf/commit/ec074ec56fa2e6db8367273aa869c5f71057935f))
* **deps:** Update Rust crates ([abe9bfe](https://github.com/Forgeshelf/forgeshelf/commit/abe9bfe77735ba140b8fc83403638c7d7649cfbf))
* **deps:** Update Rust crates ([#15](https://github.com/Forgeshelf/forgeshelf/issues/15)) ([94d847f](https://github.com/Forgeshelf/forgeshelf/commit/94d847f06d88c961ee80217d5e614d1e715ec1fe))

## [0.3.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.2.1...v0.3.0) (2026-12-13)


### Features

* API tokens for automation ([f6a3162](https://github.com/Forgeshelf/forgeshelf/commit/f6a31621252d7758fc2a32160eec3ac2459fb2d3))
* **core:** add API token model and repository trait ([5859d2a](https://github.com/Forgeshelf/forgeshelf/commit/5859d2a04b8f76b7a9022f016e77595154d88323))
* **http:** authenticate API calls with scoped API tokens ([f40c894](https://github.com/Forgeshelf/forgeshelf/commit/f40c89492cbf4f5ff32f58e67e03fc491c64883a))
* **persistence:** store API tokens and their scopes ([4934747](https://github.com/Forgeshelf/forgeshelf/commit/49347478ab446ea3631483d94b065775b7c01025))
* **web:** add the API tokens page ([d229988](https://github.com/Forgeshelf/forgeshelf/commit/d229988958073ebb69d71ec41640e3a359090660))


### Bug Fixes

* **http:** harden API tokens after review ([4483af1](https://github.com/Forgeshelf/forgeshelf/commit/4483af10b3714138431f61aa787d9cfcf1ab5f6f))
* **web:** offer only held grants when creating an API token ([62d4807](https://github.com/Forgeshelf/forgeshelf/commit/62d48073a9595af858ceadc9f1e07df05846b785))

## [0.2.1](https://github.com/Forgeshelf/forgeshelf/compare/v0.2.0...v0.2.1) (2026-12-12)


### Bug Fixes

* **release:** attach the native packages before publishing the release ([2fee134](https://github.com/Forgeshelf/forgeshelf/commit/2fee134d1160fb3dda470b908dc9a18c96d55777))
* **release:** attach the native packages before publishing the release ([c655d36](https://github.com/Forgeshelf/forgeshelf/commit/c655d36bd8d0c64165569ae3a2e424ddf6753004))

## [0.2.0](https://github.com/Forgeshelf/forgeshelf/compare/v0.1.0...v0.2.0) (2026-12-12)


### Features

* **config:** read any setting from a NAME_FILE file ([5f3aa8f](https://github.com/Forgeshelf/forgeshelf/commit/5f3aa8f8a0dc275bce0498c23bc5bdecb2f19988))
* **http:** serve the web interface with FORGESHELF_WEB_DIR ([835a988](https://github.com/Forgeshelf/forgeshelf/commit/835a9884674e30d1cacbb18b834d9e443e29854a))
* native .deb and .rpm packages ([ea319f6](https://github.com/Forgeshelf/forgeshelf/commit/ea319f68298bb8228260067ae5655166fc47b673))
* **packaging:** static binary, .deb and .rpm with a systemd service ([0bb993c](https://github.com/Forgeshelf/forgeshelf/commit/0bb993c1fe9797635622afce0e0028bae18b0eb3))

## 0.1.0 (2026-12-12)


### Features

* **access:** effective permissions in the session, actions shown accordingly ([1309e6b](https://github.com/Forgeshelf/forgeshelf/commit/1309e6b4a072c804c1bc21192f06a5fef23b3edc))
* **access:** private shelves and read tokens ([41d2495](https://github.com/Forgeshelf/forgeshelf/commit/41d249580448e93923f63b315e642ecf963b08d7))
* **alpine:** Alpine repositories ([17b7bae](https://github.com/Forgeshelf/forgeshelf/commit/17b7baeefa70e1a9511305e167952e1080180ffa))
* **apk:** extract launcher icons on demand and cache them ([5e46366](https://github.com/Forgeshelf/forgeshelf/commit/5e46366d2554c7c1a752b7584c99dc0b3c2ae0bb))
* **appimage:** AppImage index and stable addresses ([0cbe656](https://github.com/Forgeshelf/forgeshelf/commit/0cbe656749833401fdffe3382905a510bcacf58d))
* **arch:** pacman repositories ([7d7e116](https://github.com/Forgeshelf/forgeshelf/commit/7d7e116817b78ce27e6d81ad706e5aea07808f5d))
* **auth:** accounts from an identity provider and grant origins ([ab57348](https://github.com/Forgeshelf/forgeshelf/commit/ab5734886581034cf494c22823e39836054928ff))
* **auth:** add login, JWT sessions, initial admin and casbin RBAC ([d99d594](https://github.com/Forgeshelf/forgeshelf/commit/d99d59444a3142456eeab2e7402a4c254aa67329))
* **auth:** group rules from identity providers to roles and grants ([39a3680](https://github.com/Forgeshelf/forgeshelf/commit/39a3680abdacae49a695005d0bc2be53c14108b8))
* **auth:** httpOnly session cookie instead of a token in localStorage ([f653bdb](https://github.com/Forgeshelf/forgeshelf/commit/f653bdbd9ae3fec8f5ebcea7d375226dcc40e656))
* **auth:** provider sign-in page, local login policy and account linking ([0a6af79](https://github.com/Forgeshelf/forgeshelf/commit/0a6af7920c485773a2bf50c85030e2a6f9dcbd18))
* **auth:** shorter sessions and expiring tokens for external accounts ([9cb477c](https://github.com/Forgeshelf/forgeshelf/commit/9cb477c637bebefafccb5e02a1e14a4c5aa6456b))
* **auth:** sign-in against an LDAP directory ([08201f4](https://github.com/Forgeshelf/forgeshelf/commit/08201f486fbf6259729d4bd36f9845b833cbd132))
* **auth:** sign-in with an OpenID Connect provider ([9e711ac](https://github.com/Forgeshelf/forgeshelf/commit/9e711ac244681cef0faa59cbdc9af6db76a441f3))
* **auth:** sign-in with GitHub ([dc45ace](https://github.com/Forgeshelf/forgeshelf/commit/dc45ace6b8f2e98f2a20e1d59e3ab22a705860ef))
* **auth:** throttle failed sign-ins per account and address ([b7a2b06](https://github.com/Forgeshelf/forgeshelf/commit/b7a2b067cb2f7da8e8481c7f046e61ea8b5634b8))
* **cache:** byte ranges, HEAD and validators on package files ([aebe6a5](https://github.com/Forgeshelf/forgeshelf/commit/aebe6a52ef8360e2f5325e8b1ef804c60963cd91))
* **cache:** cache and statistics page ([2ce6e87](https://github.com/Forgeshelf/forgeshelf/commit/2ce6e879e4752da68e294aa3936112dd5ce45be1))
* **cache:** download package files on first request, cache them verified ([be12050](https://github.com/Forgeshelf/forgeshelf/commit/be120500407e24a44105f5fc3227e271e1589aa0))
* **cache:** one download per package file, shared by concurrent clients ([089536c](https://github.com/Forgeshelf/forgeshelf/commit/089536c9e144ad608196331416881739c773e038))
* **dashboard:** count the week's releases on the server ([c336912](https://github.com/Forgeshelf/forgeshelf/commit/c33691258eb6bd5e454b4a4285cf25c74840f973))
* **docker:** add backend and web images, Caddy and compose stack ([d5de1a8](https://github.com/Forgeshelf/forgeshelf/commit/d5de1a8e108a37ed0427c24cdc586e36f850254f))
* **docker:** release images by version and deploy examples for SQLite and PostgreSQL ([c2f11f0](https://github.com/Forgeshelf/forgeshelf/commit/c2f11f08da81f2ab2ad9552217e1ba61a86bf6eb))
* **environments:** pin shelves under named environments with promotion and rollback ([09c1d73](https://github.com/Forgeshelf/forgeshelf/commit/09c1d737b16cc8419c29912ff40cb5dcc542958d))
* **events:** emit and store release_published events ([21f4c04](https://github.com/Forgeshelf/forgeshelf/commit/21f4c04e27013e783f235a44b63b0d8680451673))
* **fdroid:** generate F-Droid index v2 and v1 for the F-Droid shelf ([c8138e7](https://github.com/Forgeshelf/forgeshelf/commit/c8138e778b84433573f15fb051194244961dcb85))
* **fdroid:** serve the F-Droid repository at /fdroid/repo ([c374514](https://github.com/Forgeshelf/forgeshelf/commit/c374514f9b1f8f198986f8243c108920357731a6))
* **fdroid:** sign F-Droid indexes as JARs with an instance RSA key ([fca67e9](https://github.com/Forgeshelf/forgeshelf/commit/fca67e9b04bb4446da8520df04bf78e16a28cce5))
* **forge:** add Forge trait and GitHub releases client ([bcaa8e8](https://github.com/Forgeshelf/forgeshelf/commit/bcaa8e8bed31f8c68d1203c4633e32b093041050))
* **forge:** private repository assets through the API, token never in a URL ([cd23365](https://github.com/Forgeshelf/forgeshelf/commit/cd2336509751672dd87c1d616d671088f83cbb5f))
* **forge:** read asset byte ranges through GitHub redirects ([94c383e](https://github.com/Forgeshelf/forgeshelf/commit/94c383eb761275f0b452ca90859e06bd0b4aeea0))
* **forges:** Forgejo and Gitea forges, Codeberg by default ([dfb4e42](https://github.com/Forgeshelf/forgeshelf/commit/dfb4e4275a5ab36181decae9e45a58f3b91610f6))
* **forges:** GitLab forge, gitlab.com by default ([3899a67](https://github.com/Forgeshelf/forgeshelf/commit/3899a6736eeff399e13ced1eb15e0e89e839f227))
* **formats:** generate signed APT suites ([e680357](https://github.com/Forgeshelf/forgeshelf/commit/e680357e422eb37c9ff54179d3584a6f7a9befd0))
* **formats:** generate signed RPM repository metadata ([bdb19d1](https://github.com/Forgeshelf/forgeshelf/commit/bdb19d13c6205a7f60713f45a13694efb778f436))
* **formats:** parse .deb control files from ranged reads ([e0985a5](https://github.com/Forgeshelf/forgeshelf/commit/e0985a51a0f497cc128573377257b365f645f312))
* **formats:** parse .rpm headers from ranged reads ([62a2600](https://github.com/Forgeshelf/forgeshelf/commit/62a26002c860c6cb1342016139e37cba4897b141))
* **formats:** parse APK manifests and signers through HTTP ranges ([63cdfb3](https://github.com/Forgeshelf/forgeshelf/commit/63cdfb35476aaefba885d2362e0adca414bfd9f8))
* **http:** add Actix server with health, config, request id and CORS ([98412e1](https://github.com/Forgeshelf/forgeshelf/commit/98412e14ffcb40f503a625293136897c28b8239f))
* **http:** serve APT and RPM repositories from snapshots ([f75d7fa](https://github.com/Forgeshelf/forgeshelf/commit/f75d7fa1fa298df10aa12b7817c5003721df78d4))
* **janitor:** evict cached packages by size or idle time, prune snapshots ([92cb2b1](https://github.com/Forgeshelf/forgeshelf/commit/92cb2b1b165361ba730ef0cc37f86bd73d28e778))
* **metrics:** Prometheus metrics and a readiness probe ([383aeb1](https://github.com/Forgeshelf/forgeshelf/commit/383aeb120ff9b8c4ab8672e79ad2961b28bc9d6f))
* **notify:** announce new releases by webhook, ntfy and email ([ef74174](https://github.com/Forgeshelf/forgeshelf/commit/ef74174ff6c4ec5f67a6271f3eeaa2ba01e87866))
* **persistence:** add initial schema, entities and migrations ([7e80a3b](https://github.com/Forgeshelf/forgeshelf/commit/7e80a3bf47b78b065a37e507961a91ec5de6e484))
* **repositories:** F-Droid address with its fingerprint and QR code ([0263e2d](https://github.com/Forgeshelf/forgeshelf/commit/0263e2dcbfe474c1b30eba82d42c2b8094dbef33))
* **repositories:** installation snippets per channel, anonymous or with a token ([768e5e8](https://github.com/Forgeshelf/forgeshelf/commit/768e5e88aac52a4f93a3423680e9191d4f4fae30))
* **shelves:** a repository of its own for each source at /gh/{owner}/{repo} ([d2f19ba](https://github.com/Forgeshelf/forgeshelf/commit/d2f19ba053b367f0513a315be4c70c73d47e6a85))
* **shelves:** create, edit and delete repositories ([4bc0f5e](https://github.com/Forgeshelf/forgeshelf/commit/4bc0f5e1d44b29fe2213367c6344126ea82acf7c))
* **shelves:** optional signing key per shelf ([241bf7f](https://github.com/Forgeshelf/forgeshelf/commit/241bf7f43f04cd8ca8055af9409f97321d3f35cf))
* **shelves:** shelf contents per channel and repositories page ([6298eb9](https://github.com/Forgeshelf/forgeshelf/commit/6298eb9c866b40ffd0e60f316d12654530642f70))
* **signing:** instance OpenPGP key for repository metadata ([a6920a1](https://github.com/Forgeshelf/forgeshelf/commit/a6920a174e8c11827b613d0fdb535623b5e9aa7f))
* **sources:** add sources CRUD API with selection rules ([7232f80](https://github.com/Forgeshelf/forgeshelf/commit/7232f80c15a55868d81c8ead7ce9ebf4922f480d))
* **sources:** GitHub repository suggestions and release preview ([ed3bf0b](https://github.com/Forgeshelf/forgeshelf/commit/ed3bf0bebfef9e20e3de919d48955bdea982b68c))
* **storage:** blob store for the binary cache on disk or S3 ([f241fd1](https://github.com/Forgeshelf/forgeshelf/commit/f241fd1bf2e1364ae52e647b298227112db647d3))
* **sync:** add source poller and background polling worker ([645d905](https://github.com/Forgeshelf/forgeshelf/commit/645d90540c3233f1ce12cb2bc5f3372b732bd348))
* **sync:** index package headers into package_meta ([0664c11](https://github.com/Forgeshelf/forgeshelf/commit/0664c115127b2f6031b34bff750591f872877eaf))
* **sync:** publish shelf channels as immutable snapshots ([3b84984](https://github.com/Forgeshelf/forgeshelf/commit/3b849843a4d002d3ae4a2ee8f116e06a12e61ca0))
* **sync:** store releases and package assets in the database ([7a4e9db](https://github.com/Forgeshelf/forgeshelf/commit/7a4e9dbb4e2af27786c69947516691004cee5760))
* **tasks:** tasks page with live logs over server-sent events ([97a2a72](https://github.com/Forgeshelf/forgeshelf/commit/97a2a7218ad0bf071c4017b3c4baf3364266f3da))
* **tokens:** limit a read token to some shelves ([7137c6d](https://github.com/Forgeshelf/forgeshelf/commit/7137c6de79ec298719ff0f6bdddea200d162cf66))
* **users:** user administration page with casbin grants ([663e46d](https://github.com/Forgeshelf/forgeshelf/commit/663e46d559e494f2b62e910165dddbe36eabbc8f))
* **web:** add dashboard with activity feed and sources needing attention ([43a9e45](https://github.com/Forgeshelf/forgeshelf/commit/43a9e4556884a5eae8911d571c6db09fbfc50319))
* **web:** add sign-in page, session store and app layout ([a0838b2](https://github.com/Forgeshelf/forgeshelf/commit/a0838b220d137e2747d2e278c515f12f7039ce97))
* **web:** add source detail page with releases and packages ([5ac5d9c](https://github.com/Forgeshelf/forgeshelf/commit/5ac5d9cdac51560665456be93892336617930552))
* **web:** add sources page with add, edit, delete and check now ([333ecec](https://github.com/Forgeshelf/forgeshelf/commit/333ecec287c9db2e420b5aa7c642ccbd0852c857))
* **web:** new F-shaped logo, shared by the app and the favicon ([52f60e1](https://github.com/Forgeshelf/forgeshelf/commit/52f60e167b13d81e3e16889096811fcb081cdddb))
* **web:** one repository per row on the repositories page ([8475cfb](https://github.com/Forgeshelf/forgeshelf/commit/8475cfbf22a805f41fe31af9712b3b9eea3aee07))
* **web:** settings page for language and theme, browser language by default ([65ccbfb](https://github.com/Forgeshelf/forgeshelf/commit/65ccbfb68ae82d9267a5825b179d71483972fed8))


### Bug Fixes

* **access:** read tokens stop working when their creator is disabled ([f3e1dab](https://github.com/Forgeshelf/forgeshelf/commit/f3e1dab47a950dfe91402047098c657e22ff8bd1))
* **arch:** refuse compression windows over 64 MiB ([e2a62b0](https://github.com/Forgeshelf/forgeshelf/commit/e2a62b0e58344794329eac5fa94210d2896a0494))
* **auth:** cap the sign-ins in progress ([0009f8d](https://github.com/Forgeshelf/forgeshelf/commit/0009f8d4b82cb655a1c1aa26ba61396fdf8d73e9))
* **backend:** bound rpm file lists, keep stable releases, scope by-hash ([67e594d](https://github.com/Forgeshelf/forgeshelf/commit/67e594d329730b570f7fc2c10c535c2c2a7219f6))
* **cache:** create the spool file before others can join a download ([115f4df](https://github.com/Forgeshelf/forgeshelf/commit/115f4df2116e9051200abaf1d986b143b54fa266))
* **cache:** give each download a spool file of its own ([dae0e24](https://github.com/Forgeshelf/forgeshelf/commit/dae0e244defa131a4dc7afaf74fc998c16ccdaeb))
* **docker:** default the build jobs to what cargo accepts ([2be1960](https://github.com/Forgeshelf/forgeshelf/commit/2be1960a550cab2433816a06eb7a5deb5508dfac))
* **environments:** roll back one promotion further each time ([5054fc7](https://github.com/Forgeshelf/forgeshelf/commit/5054fc748aae2dbc88bffc47f9cf8b3dd87fd5c5))
* **fdroid:** link apps to the repository on their own forge ([b773d56](https://github.com/Forgeshelf/forgeshelf/commit/b773d56bfb8973537e75504e31490f6029152055))
* **fdroid:** list each icon with its SHA-256 and size ([7d029c2](https://github.com/Forgeshelf/forgeshelf/commit/7d029c2187b5f39744b6e234f8d878414be11ade))
* **forges:** cap checksum file reads and time them out ([aba5270](https://github.com/Forgeshelf/forgeshelf/commit/aba5270e3ecdb99a3a9117593d643e3ac5268b04))
* **forges:** check preview names, and the userinfo subject ([58194ec](https://github.com/Forgeshelf/forgeshelf/commit/58194ec8a447ad4c71b5c045bb6c3ad16018ba0e))
* **forges:** keep downloads off internal addresses ([a6b0253](https://github.com/Forgeshelf/forgeshelf/commit/a6b02531858533765fd01b1a23e1eb5605dd47c4))
* **forges:** send the GitLab token as a bearer token ([29273fb](https://github.com/Forgeshelf/forgeshelf/commit/29273fbc43069643502cef2aa334b4805d85d1bd))
* **ldap:** read binary subjects such as objectGUID ([7655e86](https://github.com/Forgeshelf/forgeshelf/commit/7655e863858e9383760fb9ffe5dada47e3c53d4c))
* **metrics:** one label for methods outside the standard ones ([fb43641](https://github.com/Forgeshelf/forgeshelf/commit/fb4364140071e1450076f9769415f8be2effb8f0))
* **notify:** link announcements to the release page of their forge ([7e6f01a](https://github.com/Forgeshelf/forgeshelf/commit/7e6f01a664959185d32c76bdc3832336df824403))
* **persistence:** take the SQLite write lock at BEGIN ([c82a89e](https://github.com/Forgeshelf/forgeshelf/commit/c82a89eb3667f3a7fd29ce51b4add13079bdd2d3))
* **repositories:** serve a shelf only the files of its own sources ([21051d8](https://github.com/Forgeshelf/forgeshelf/commit/21051d86f8e1d93ee2a352692fa009528878337b))
* **repositories:** serve AppImage shelves by slug, /gh for GitHub only ([0fda103](https://github.com/Forgeshelf/forgeshelf/commit/0fda1038e45706094d79d485f7c91f0395dbf908))
* **security:** protect the stored key later, redact secrets, validate fields ([7e7763b](https://github.com/Forgeshelf/forgeshelf/commit/7e7763bc82c682d8c77036e951f793e56680f3f8))
* **shelves:** create the Alpine, Arch and AppImage default shelves private ([5a00c9f](https://github.com/Forgeshelf/forgeshelf/commit/5a00c9fd534d55dd67b8f341173399c36286b0b6))
* **shelves:** let shelf admins add only sources they can read ([eb898b0](https://github.com/Forgeshelf/forgeshelf/commit/eb898b084960615bdb444a5167dd6e353fedda59))
* **sources:** name the chosen forge in the repository field ([af5fd8f](https://github.com/Forgeshelf/forgeshelf/commit/af5fd8f8574a723d5928a78a7b1deb3ead70b103))
* **sync:** keep background work going after failures and panics ([bd647c1](https://github.com/Forgeshelf/forgeshelf/commit/bd647c196bcd425b84fcc9f66647d8ff2f96c555))
* **tokens:** limit read tokens to what their creator still reads ([7a411e1](https://github.com/Forgeshelf/forgeshelf/commit/7a411e14183b9a315f54539a84c204c1e00882e2))
* **tokens:** tell tokens whose shelves were deleted from those reading all ([3c4d7c2](https://github.com/Forgeshelf/forgeshelf/commit/3c4d7c264e4a15d2bfa03f00fcd1c2a87fba8e5f))
* **ui:** show each source's own forge instead of GitHub ([3c63002](https://github.com/Forgeshelf/forgeshelf/commit/3c63002c8c54e23a1f58294173cfd0e8934bfb3f))
* **ui:** show the Git logo for Forgejo forges ([0293647](https://github.com/Forgeshelf/forgeshelf/commit/029364768a05ca1699b8d463ccc0c286c9c07c45))
* **web:** commit the test session helper hidden by a .gitignore rule ([c917709](https://github.com/Forgeshelf/forgeshelf/commit/c91770999ec522c88496c4c2cebb0e5fd1787135))
* **web:** keep the test session helper in step with the user type ([f3b6f56](https://github.com/Forgeshelf/forgeshelf/commit/f3b6f5645c2929736dcc029b9921a40154998ca3))
* **web:** keyboard-reachable hints and smoother forms and pages ([7f07187](https://github.com/Forgeshelf/forgeshelf/commit/7f07187da49562234cd2cd852da38b5e6f238536))
* **web:** logo outline, token secret, refresh leak, contrast, locale ([2b32510](https://github.com/Forgeshelf/forgeshelf/commit/2b325105c85efcebef4eab0fde53d3ec9c25a7b0))
* **web:** plural forms for the dashboard's enabled sources ([4097e27](https://github.com/Forgeshelf/forgeshelf/commit/4097e271e5bb29cb2bc679252f7c340d0eec7e4d))
* **web:** status colours readable as text in both themes ([4fb51a1](https://github.com/Forgeshelf/forgeshelf/commit/4fb51a1e297a870f143067625c1202e998696d99))
* **web:** translated server errors, plurals, degraded backend state ([458fe4a](https://github.com/Forgeshelf/forgeshelf/commit/458fe4a6783872e5d75549f802bb85d842038490))


### Performance

* **http:** answer conditional repository requests without the blob ([8881dea](https://github.com/Forgeshelf/forgeshelf/commit/8881dea2596ba1b652f478010136119c25809d06))
