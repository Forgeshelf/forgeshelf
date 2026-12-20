# Changelog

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
